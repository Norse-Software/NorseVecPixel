//! Loading plugins and running their filters inside wasmtime.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use wasmtime::{Config, Engine, Instance, Module, Store, StoreLimits, StoreLimitsBuilder, Trap};

use crate::manifest::{MAX_MANIFEST_BYTES, Manifest};

/// The biggest module file that is read.
const MAX_WASM_BYTES: u64 = 32 * 1024 * 1024;
/// The newest interface version a plugin may report (1 still loads).
pub const ABI_VERSION: i32 = 2;

/// A picture a plugin read from a file: RGBA8, sRGB, straight alpha.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The biggest picture accepted from a plugin and the biggest file it may write.
pub const MAX_IMPORT_PIXELS: u64 = 100_000_000;
pub const MAX_EXPORT_BYTES: usize = 256 * 1024 * 1024;
/// The biggest answer of a data call (a command or an AI service): a picture as base64 may be
/// big, a list of operations is small.
pub const MAX_CALL_OUTPUT: usize = 96 * 1024 * 1024;

/// What a call may use. A plugin that needs more is stopped, not given more.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Work (wasmtime fuel, roughly one unit per instruction) every call may do besides the
    /// per-pixel part.
    pub fuel_base: u64,
    /// Work per pixel of the picture.
    pub fuel_per_pixel: u64,
    /// The memory a call may use is at least this many bytes ...
    pub memory_min: usize,
    /// ... and at most this many times the size of the picture, but never more than `memory_max`.
    pub memory_times_picture: usize,
    pub memory_max: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel_base: 50_000_000,
            fuel_per_pixel: 3_000,
            memory_min: 64 * 1024 * 1024,
            memory_times_picture: 8,
            memory_max: 1536 * 1024 * 1024,
        }
    }
}

impl Limits {
    /// For reading a file: the picture can be much bigger than the file, so the memory limit is
    /// generous and the work counts per byte of the file.
    pub fn for_import() -> Self {
        Self {
            fuel_base: 500_000_000,
            fuel_per_pixel: 20_000,
            memory_min: 768 * 1024 * 1024,
            memory_times_picture: 8,
            memory_max: 1536 * 1024 * 1024,
        }
    }

    fn fuel(&self, pixels: u64) -> u64 {
        self.fuel_base
            .saturating_add(self.fuel_per_pixel.saturating_mul(pixels))
    }

    fn memory(&self, picture_bytes: usize) -> usize {
        picture_bytes
            .saturating_mul(self.memory_times_picture)
            .max(self.memory_min)
            .min(self.memory_max)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PluginError {
    /// The plugin or its module is not usable (reason).
    Invalid(String),
    /// It did more work than it was allowed.
    TooSlow,
    /// It asked for more memory than it was allowed.
    TooBig,
    /// It crashed (reason).
    Crashed(String),
    /// It answered with an error code.
    Failed(i32),
    /// The picture or the answer did not fit (a pointer outside the plugin's memory).
    BadMemory(String),
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PluginError::Invalid(s) => write!(f, "{s}"),
            PluginError::TooSlow => write!(f, "the plugin took too long and was stopped"),
            PluginError::TooBig => write!(f, "the plugin needed too much memory and was stopped"),
            PluginError::Crashed(s) => write!(f, "the plugin crashed: {s}"),
            PluginError::Failed(code) => write!(f, "the plugin reported an error ({code})"),
            PluginError::BadMemory(s) => write!(f, "the plugin used memory wrongly: {s}"),
        }
    }
}

impl std::error::Error for PluginError {}

/// How the plugin got on when it was loaded.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Ready,
    /// Not usable, and why.
    Failed(String),
}

/// One plugin folder.
pub struct Plugin {
    pub dir: PathBuf,
    /// `None` when even the manifest could not be read.
    pub manifest: Option<Manifest>,
    pub status: Status,
    module: Option<Module>,
    /// The interface version the module speaks (1 or 2; 0 when it is not usable).
    pub abi: i32,
    engine: Engine,
}

/// The runtime all plugins share.
#[derive(Clone)]
pub struct PluginHost {
    engine: Engine,
}

struct Ctx {
    limits: StoreLimits,
}

fn engine() -> Result<Engine, String> {
    let mut config = Config::new();
    // Work is counted, so a loop that never ends runs out of fuel.
    config.consume_fuel(true);
    config.max_wasm_stack(512 * 1024);
    Engine::new(&config).map_err(|e| e.to_string())
}

impl PluginHost {
    pub fn new() -> Result<Self, String> {
        Ok(Self { engine: engine()? })
    }

    /// Reads one plugin folder. Never fails: a plugin that cannot be used is returned with a
    /// `Failed` status and the reason.
    pub fn load(&self, dir: &Path) -> Plugin {
        let fail = |manifest: Option<Manifest>, why: String| Plugin {
            dir: dir.to_path_buf(),
            manifest,
            status: Status::Failed(why),
            module: None,
            abi: 0,
            engine: self.engine.clone(),
        };
        let manifest_path = dir.join("manifest.json");
        let text = match read_small(&manifest_path, MAX_MANIFEST_BYTES as u64) {
            Ok(t) => t,
            Err(e) => return fail(None, format!("manifest.json: {e}")),
        };
        let manifest = match Manifest::parse(&String::from_utf8_lossy(&text)) {
            Ok(m) => m,
            Err(e) => return fail(None, e),
        };
        let wasm = match read_small(&dir.join(&manifest.wasm), MAX_WASM_BYTES) {
            Ok(b) => b,
            Err(e) => return fail(Some(manifest.clone()), format!("{}: {e}", manifest.wasm)),
        };
        let module = match Module::new(&self.engine, &wasm) {
            Ok(m) => m,
            Err(e) => {
                return fail(Some(manifest), format!("the module is not valid: {e}"));
            }
        };
        let abi = match check_module(&self.engine, &module, &manifest) {
            Ok(v) => v,
            Err(e) => return fail(Some(manifest), e.to_string()),
        };
        Plugin {
            dir: dir.to_path_buf(),
            manifest: Some(manifest),
            status: Status::Ready,
            module: Some(module),
            abi,
            engine: self.engine.clone(),
        }
    }
}

fn read_small(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("is not a file".into());
    }
    if meta.len() > max {
        return Err("is too big".into());
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// Every plugin in the subfolders of `root`, sorted by folder name. A folder without a
/// `manifest.json` is not a plugin and is skipped; a second plugin with the same id is marked
/// as failed.
pub fn load_folder(host: &PluginHost, root: &Path) -> Vec<Arc<Plugin>> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("manifest.json").exists())
        .collect();
    dirs.sort();
    let mut out: Vec<Arc<Plugin>> = Vec::new();
    for dir in dirs.into_iter().take(200) {
        let mut plugin = host.load(&dir);
        let id = plugin.manifest.as_ref().map(|m| m.id.clone());
        if let Some(id) = id
            && out
                .iter()
                .any(|p| p.manifest.as_ref().is_some_and(|m| m.id == id))
        {
            plugin.status = Status::Failed(format!("another plugin already has the id \"{id}\""));
            plugin.module = None;
        }
        out.push(Arc::new(plugin));
    }
    out
}

/// Fuel and memory for the check at load time.
fn probe_limits() -> Limits {
    Limits {
        fuel_base: 5_000_000,
        fuel_per_pixel: 0,
        memory_min: 64 * 1024 * 1024,
        memory_times_picture: 0,
        memory_max: 64 * 1024 * 1024,
    }
}

fn new_store(
    engine: &Engine,
    limits: &Limits,
    pixels: u64,
    picture_bytes: usize,
) -> Result<Store<Ctx>, PluginError> {
    let mut store = Store::new(
        engine,
        Ctx {
            limits: StoreLimitsBuilder::new()
                .memory_size(limits.memory(picture_bytes))
                .instances(1)
                .memories(1)
                .tables(4)
                .table_elements(20_000)
                .build(),
        },
    );
    store.limiter(|c| &mut c.limits);
    store
        .set_fuel(limits.fuel(pixels))
        .map_err(|e| PluginError::Invalid(e.to_string()))?;
    Ok(store)
}

fn to_error(e: wasmtime::Error) -> PluginError {
    match e.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => PluginError::TooSlow,
        Some(t) => PluginError::Crashed(t.to_string()),
        None => {
            let text = e.to_string();
            if text.contains("memory") && text.contains("limit") {
                PluginError::TooBig
            } else {
                PluginError::Crashed(text.lines().next().unwrap_or("").to_string())
            }
        }
    }
}

/// A plugin must import nothing, export memory and the functions of the interface, and say it
/// speaks version 1 or 2 (2 when the manifest uses version 2 features). Checked by really
/// starting it, with small limits. Gives the version.
fn check_module(engine: &Engine, module: &Module, manifest: &Manifest) -> Result<i32, PluginError> {
    if let Some(i) = module.imports().next() {
        return Err(PluginError::Invalid(format!(
            "the module asks for \"{}.{}\", but plugins get nothing from outside",
            i.module(),
            i.name()
        )));
    }
    let limits = probe_limits();
    let mut store = new_store(engine, &limits, 0, 0)?;
    let instance = Instance::new(&mut store, module, &[]).map_err(to_error)?;
    if instance.get_memory(&mut store, "memory").is_none() {
        return Err(PluginError::Invalid(
            "the module does not export \"memory\"".into(),
        ));
    }
    let version = instance
        .get_typed_func::<(), i32>(&mut store, "nvp_abi_version")
        .map_err(|_| PluginError::Invalid("the module has no nvp_abi_version() -> i32".into()))?
        .call(&mut store, ())
        .map_err(to_error)?;
    if !(1..=ABI_VERSION).contains(&version) {
        return Err(PluginError::Invalid(format!(
            "the plugin speaks interface version {version}, this program versions 1 to {ABI_VERSION}"
        )));
    }
    if manifest.needs_v2() && version < 2 {
        return Err(PluginError::Invalid(
            "the manifest asks for permissions or reads, which need a module of interface version 2"
                .into(),
        ));
    }
    instance
        .get_typed_func::<i32, i32>(&mut store, "nvp_alloc")
        .map_err(|_| PluginError::Invalid("the module has no nvp_alloc(i32) -> i32".into()))?;
    if !manifest.filters.is_empty() {
        instance
            .get_typed_func::<(i32, i32, i32, i32, i32, i32), i32>(&mut store, "nvp_filter")
            .map_err(|_| {
                PluginError::Invalid(
                    "the manifest has filters but the module has no nvp_filter(i32 x 6) -> i32"
                        .into(),
                )
            })?;
    }
    if manifest.formats.iter().any(|f| f.import) {
        instance
            .get_typed_func::<(i32, i32, i32), i64>(&mut store, "nvp_import")
            .map_err(|_| {
                PluginError::Invalid(
                    "a format reads files but the module has no nvp_import(i32 x 3) -> i64".into(),
                )
            })?;
    }
    if manifest.formats.iter().any(|f| f.export) {
        instance
            .get_typed_func::<(i32, i32, i32, i32, i32, i32), i64>(&mut store, "nvp_export")
            .map_err(|_| {
                PluginError::Invalid(
                    "a format writes files but the module has no nvp_export(i32 x 6) -> i64".into(),
                )
            })?;
    }
    if !manifest.ai_providers.is_empty() {
        for name in ["nvp_ai_build", "nvp_ai_parse"] {
            instance
                .get_typed_func::<(i32, i32, i32), i64>(&mut store, name)
                .map_err(|_| {
                    PluginError::Invalid(format!(
                        "the manifest has AI services but the module has no {name}(i32 x 3) -> i64"
                    ))
                })?;
        }
    }
    if !manifest.commands.is_empty() {
        instance
            .get_typed_func::<(i32, i32, i32), i64>(&mut store, "nvp_command")
            .map_err(|_| {
                PluginError::Invalid(
                    "the manifest has commands but the module has no nvp_command(i32 x 3) -> i64"
                        .into(),
                )
            })?;
    }
    Ok(version)
}

impl Plugin {
    pub fn is_ready(&self) -> bool {
        self.status == Status::Ready
    }

    /// Reads `file` with import format `format_id`. The plugin answers with the width and height
    /// (two little-endian u32) followed by `width * height * 4` bytes of RGBA8.
    pub fn run_import(
        &self,
        format_id: &str,
        file: &[u8],
        limits: &Limits,
    ) -> Result<ImportedImage, PluginError> {
        let (Some(manifest), Some(module)) = (&self.manifest, &self.module) else {
            return Err(PluginError::Invalid("the plugin is not ready".into()));
        };
        let index = manifest
            .formats
            .iter()
            .position(|f| f.id == format_id && f.import)
            .ok_or_else(|| {
                PluginError::Invalid(format!("no format \"{format_id}\" that reads files"))
            })?;
        let mut store = new_store(&self.engine, limits, file.len() as u64, file.len())?;
        let instance = Instance::new(&mut store, module, &[]).map_err(to_error)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| PluginError::Invalid("no memory".into()))?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&mut store, "nvp_alloc")
            .map_err(|e| PluginError::Invalid(e.to_string()))?;
        let import = instance
            .get_typed_func::<(i32, i32, i32), i64>(&mut store, "nvp_import")
            .map_err(|_| PluginError::Invalid("the module has no nvp_import".into()))?;
        let len = i32::try_from(file.len())
            .map_err(|_| PluginError::BadMemory("the file is too big".into()))?;
        let ptr = alloc.call(&mut store, len.max(1)).map_err(to_error)?;
        if ptr == 0 {
            return Err(PluginError::TooBig);
        }
        memory
            .write(&mut store, ptr as u32 as usize, file)
            .map_err(|_| {
                PluginError::BadMemory("nvp_alloc gave an address outside its memory".into())
            })?;
        let packed = import
            .call(&mut store, (index as i32, ptr, len))
            .map_err(to_error)? as u64;
        if packed == 0 {
            return Err(PluginError::Invalid(
                "the plugin could not read this file".into(),
            ));
        }
        let (out_ptr, out_len) = ((packed & 0xFFFF_FFFF) as usize, (packed >> 32) as usize);
        if !(8..=MAX_IMPORT_PIXELS as usize * 4 + 8).contains(&out_len) {
            return Err(PluginError::BadMemory(
                "the picture has an impossible size".into(),
            ));
        }
        let mut head = [0u8; 8];
        memory.read(&store, out_ptr, &mut head).map_err(|_| {
            PluginError::BadMemory("the answer is outside the plugin's memory".into())
        })?;
        let width = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let height = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        let pixels = u64::from(width) * u64::from(height);
        if width == 0
            || height == 0
            || width > 16384
            || height > 16384
            || pixels > MAX_IMPORT_PIXELS
            || out_len as u64 != pixels * 4 + 8
        {
            return Err(PluginError::BadMemory(
                "the picture's size does not match its data".into(),
            ));
        }
        let mut rgba = vec![0u8; (pixels * 4) as usize];
        memory.read(&store, out_ptr + 8, &mut rgba).map_err(|_| {
            PluginError::BadMemory("the picture is outside the plugin's memory".into())
        })?;
        Ok(ImportedImage {
            width,
            height,
            rgba,
        })
    }

    /// Writes the picture (`width * height` RGBA8) with export format `format_id`; returns the
    /// bytes of the file. `params` are the format's settings, like a filter's.
    pub fn run_export(
        &self,
        format_id: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
        params: &[f32],
        limits: &Limits,
    ) -> Result<Vec<u8>, PluginError> {
        let (Some(manifest), Some(module)) = (&self.manifest, &self.module) else {
            return Err(PluginError::Invalid("the plugin is not ready".into()));
        };
        let index = manifest
            .formats
            .iter()
            .position(|f| f.id == format_id && f.export)
            .ok_or_else(|| {
                PluginError::Invalid(format!("no format \"{format_id}\" that writes files"))
            })?;
        let decl = &manifest.formats[index];
        let pixels = u64::from(width) * u64::from(height);
        if width == 0 || height == 0 || rgba.len() as u64 != pixels * 4 {
            return Err(PluginError::Invalid(
                "the picture has the wrong size".into(),
            ));
        }
        let values: Vec<f32> = decl
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| p.clamp(params.get(i).copied().unwrap_or_else(|| p.default_value())))
            .collect();
        let mut store = new_store(&self.engine, limits, pixels, rgba.len())?;
        let instance = Instance::new(&mut store, module, &[]).map_err(to_error)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| PluginError::Invalid("no memory".into()))?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&mut store, "nvp_alloc")
            .map_err(|e| PluginError::Invalid(e.to_string()))?;
        let export = instance
            .get_typed_func::<(i32, i32, i32, i32, i32, i32), i64>(&mut store, "nvp_export")
            .map_err(|_| PluginError::Invalid("the module has no nvp_export".into()))?;
        let put = |store: &mut Store<Ctx>, bytes: &[u8]| -> Result<i32, PluginError> {
            let len = i32::try_from(bytes.len())
                .map_err(|_| PluginError::BadMemory("the data is too big".into()))?;
            let ptr = alloc.call(&mut *store, len.max(1)).map_err(to_error)?;
            if ptr == 0 {
                return Err(PluginError::TooBig);
            }
            memory
                .write(&mut *store, ptr as u32 as usize, bytes)
                .map_err(|_| {
                    PluginError::BadMemory("nvp_alloc gave an address outside its memory".into())
                })?;
            Ok(ptr)
        };
        let pic_ptr = put(&mut store, rgba)?;
        let param_bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let param_ptr = put(&mut store, &param_bytes)?;
        let packed = export
            .call(
                &mut store,
                (
                    index as i32,
                    pic_ptr,
                    width as i32,
                    height as i32,
                    param_ptr,
                    values.len() as i32,
                ),
            )
            .map_err(to_error)? as u64;
        if packed == 0 {
            return Err(PluginError::Invalid(
                "the plugin could not write this picture".into(),
            ));
        }
        let (out_ptr, out_len) = ((packed & 0xFFFF_FFFF) as usize, (packed >> 32) as usize);
        if out_len == 0 || out_len > MAX_EXPORT_BYTES {
            return Err(PluginError::BadMemory(
                "the file has an impossible size".into(),
            ));
        }
        let mut out = vec![0u8; out_len];
        memory.read(&store, out_ptr, &mut out).map_err(|_| {
            PluginError::BadMemory("the file is outside the plugin's memory".into())
        })?;
        Ok(out)
    }

    /// Runs menu command `command_id` with `input` (see `command_input`) and returns the bytes
    /// of its answer (empty when it had nothing to say).
    pub fn run_command(
        &self,
        command_id: &str,
        input: &[u8],
        limits: &Limits,
    ) -> Result<Vec<u8>, PluginError> {
        let index = self
            .manifest
            .as_ref()
            .and_then(|m| m.commands.iter().position(|c| c.id == command_id))
            .ok_or_else(|| PluginError::Invalid(format!("no command \"{command_id}\"")))?;
        self.call_data("nvp_command", index, input, limits)
    }

    /// Calls an export of the form `(index, ptr, len) -> i64` with `input` in the plugin's memory
    /// and returns the bytes it answers with (empty for `0`).
    pub fn call_data(
        &self,
        export: &str,
        index: usize,
        input: &[u8],
        limits: &Limits,
    ) -> Result<Vec<u8>, PluginError> {
        let (Some(_), Some(module)) = (&self.manifest, &self.module) else {
            return Err(PluginError::Invalid("the plugin is not ready".into()));
        };
        let mut store = new_store(&self.engine, limits, 0, input.len())?;
        let instance = Instance::new(&mut store, module, &[]).map_err(to_error)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| PluginError::Invalid("no memory".into()))?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&mut store, "nvp_alloc")
            .map_err(|e| PluginError::Invalid(e.to_string()))?;
        let command = instance
            .get_typed_func::<(i32, i32, i32), i64>(&mut store, export)
            .map_err(|_| PluginError::Invalid(format!("the module has no {export}")))?;
        let len = i32::try_from(input.len())
            .map_err(|_| PluginError::BadMemory("the input is too big".into()))?;
        let ptr = alloc.call(&mut store, len.max(1)).map_err(to_error)?;
        if ptr == 0 {
            return Err(PluginError::TooBig);
        }
        memory
            .write(&mut store, ptr as u32 as usize, input)
            .map_err(|_| {
                PluginError::BadMemory("nvp_alloc gave an address outside its memory".into())
            })?;
        let packed = command
            .call(&mut store, (index as i32, ptr, len))
            .map_err(to_error)? as u64;
        if packed == 0 {
            return Ok(Vec::new());
        }
        let (out_ptr, out_len) = ((packed & 0xFFFF_FFFF) as usize, (packed >> 32) as usize);
        if out_len > MAX_CALL_OUTPUT {
            return Err(PluginError::BadMemory("the answer is too big".into()));
        }
        let mut out = vec![0u8; out_len];
        memory.read(&store, out_ptr, &mut out).map_err(|_| {
            PluginError::BadMemory("the answer is outside the plugin's memory".into())
        })?;
        Ok(out)
    }

    /// Runs filter `filter_id` on `rgba` (`width * height` RGBA8 pixels) and returns the new
    /// pixels. `params` are the values of the filter's settings in the order of the manifest
    /// (they are brought into range first).
    pub fn run_filter(
        &self,
        filter_id: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
        params: &[f32],
        limits: &Limits,
    ) -> Result<Vec<u8>, PluginError> {
        let (Some(manifest), Some(module)) = (&self.manifest, &self.module) else {
            return Err(PluginError::Invalid("the plugin is not ready".into()));
        };
        let index = manifest
            .filters
            .iter()
            .position(|f| f.id == filter_id)
            .ok_or_else(|| PluginError::Invalid(format!("no filter \"{filter_id}\"")))?;
        let decl = &manifest.filters[index];
        let pixels = u64::from(width) * u64::from(height);
        if width == 0 || height == 0 || rgba.len() as u64 != pixels * 4 {
            return Err(PluginError::Invalid(
                "the picture has the wrong size".into(),
            ));
        }
        let values: Vec<f32> = decl
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| p.clamp(params.get(i).copied().unwrap_or_else(|| p.default_value())))
            .collect();
        let mut store = new_store(&self.engine, limits, pixels, rgba.len())?;
        let instance = Instance::new(&mut store, module, &[]).map_err(to_error)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| PluginError::Invalid("no memory".into()))?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&mut store, "nvp_alloc")
            .map_err(|e| PluginError::Invalid(e.to_string()))?;
        let filter = instance
            .get_typed_func::<(i32, i32, i32, i32, i32, i32), i32>(&mut store, "nvp_filter")
            .map_err(|_| {
                PluginError::Invalid(
                    "the module has no nvp_filter(i32, i32, i32, i32, i32, i32) -> i32".into(),
                )
            })?;

        let put = |store: &mut Store<Ctx>, bytes: &[u8]| -> Result<i32, PluginError> {
            let len = i32::try_from(bytes.len())
                .map_err(|_| PluginError::BadMemory("the data is too big".into()))?;
            let ptr = alloc.call(&mut *store, len.max(1)).map_err(to_error)?;
            if ptr == 0 {
                return Err(PluginError::TooBig);
            }
            memory
                .write(&mut *store, ptr as u32 as usize, bytes)
                .map_err(|_| {
                    PluginError::BadMemory("nvp_alloc gave an address outside its memory".into())
                })?;
            Ok(ptr)
        };
        let pic_ptr = put(&mut store, rgba)?;
        let param_bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let param_ptr = put(&mut store, &param_bytes)?;
        let code = filter
            .call(
                &mut store,
                (
                    index as i32,
                    pic_ptr,
                    width as i32,
                    height as i32,
                    param_ptr,
                    values.len() as i32,
                ),
            )
            .map_err(to_error)?;
        if code != 0 {
            return Err(PluginError::Failed(code));
        }
        let mut out = vec![0u8; rgba.len()];
        memory
            .read(&store, pic_ptr as u32 as usize, &mut out)
            .map_err(|_| {
                PluginError::BadMemory("the picture is outside the plugin's memory".into())
            })?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin written in the text format: a bump allocator that grows memory, filter 0
    /// inverts red, green and blue, filter 1 sets red to params[0] * 255, filter 2 loops
    /// forever, filter 3 asks for far too much memory, filter 4 returns an error code.
    const WAT: &str = r#"
    (module
      (memory (export "memory") 1)
      (global $heap (mut i32) (i32.const 1024))
      (func (export "nvp_abi_version") (result i32) i32.const 1)
      (func (export "nvp_alloc") (param $len i32) (result i32)
        (local $p i32) (local $end i32)
        global.get $heap local.set $p
        local.get $p local.get $len i32.add local.set $end
        (block $done
          (loop $grow
            local.get $end memory.size i32.const 16 i32.shl i32.le_u br_if $done
            i32.const 1 memory.grow i32.const -1 i32.eq
            (if (then i32.const 0 return))
            br $grow))
        local.get $end global.set $heap
        local.get $p)
      (func (export "nvp_filter") (param $index i32) (param $ptr i32) (param $w i32) (param $h i32)
                                 (param $pp i32) (param $pl i32) (result i32)
        (local $i i32) (local $n i32) (local $q i32)
        local.get $index i32.const 2 i32.eq
        (if (then (loop $forever br $forever)))
        local.get $index i32.const 3 i32.eq
        (if (then i32.const 1000000 i32.const 16 i32.shl memory.grow drop i32.const 5 return))
        local.get $index i32.const 4 i32.eq
        (if (then i32.const 7 return))
        local.get $w local.get $h i32.mul local.set $n
        (block $end
          (loop $next
            local.get $i local.get $n i32.ge_u br_if $end
            local.get $ptr local.get $i i32.const 2 i32.shl i32.add local.set $q
            local.get $index i32.eqz
            (if (then
              local.get $q local.get $q i32.load8_u i32.const 255 i32.xor i32.store8
              local.get $q i32.const 1 i32.add local.get $q i32.const 1 i32.add i32.load8_u i32.const 255 i32.xor i32.store8
              local.get $q i32.const 2 i32.add local.get $q i32.const 2 i32.add i32.load8_u i32.const 255 i32.xor i32.store8)
            (else
              local.get $q local.get $pp f32.load f32.const 255 f32.mul i32.trunc_f32_u i32.store8))
            local.get $i i32.const 1 i32.add local.set $i
            br $next))
        i32.const 0)
    )"#;

    const MANIFEST: &str = r#"{
      "format": "norsevecpixel-plugin", "manifest_version": 1,
      "id": "test-plugin", "name": "Test", "version": "1.0", "wasm": "plugin.wasm",
      "filters": [
        {"id": "invert", "name": "Invert"},
        {"id": "red", "name": "Red", "params": [{"id": "amount", "label": "Amount", "type": "float", "min": 0, "max": 1, "default": 0.5}]},
        {"id": "forever", "name": "Forever"},
        {"id": "hog", "name": "Hog"},
        {"id": "error", "name": "Error"}
      ]
    }"#;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvp-plugin-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_plugin(root: &Path, folder: &str, manifest: &str, wat: &str) -> PathBuf {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), manifest).unwrap();
        std::fs::write(dir.join("plugin.wasm"), wat::parse_str(wat).unwrap()).unwrap();
        dir
    }

    fn picture() -> Vec<u8> {
        (0..16u32)
            .flat_map(|i| [i as u8 * 10, 100, 200, 77])
            .collect()
    }

    #[test]
    fn a_plugin_filter_changes_the_pixels_and_gets_its_settings() {
        let root = scratch("ok");
        let dir = write_plugin(&root, "p", MANIFEST, WAT);
        let host = PluginHost::new().unwrap();
        let plugin = host.load(&dir);
        assert_eq!(plugin.status, Status::Ready, "{:?}", plugin.status);
        let src = picture();
        let out = plugin
            .run_filter("invert", &src, 4, 4, &[], &Limits::default())
            .unwrap();
        assert_eq!(out.len(), src.len());
        for (a, b) in src.chunks(4).zip(out.chunks(4)) {
            assert_eq!(b, [255 - a[0], 255 - a[1], 255 - a[2], a[3]]);
        }
        // A setting reaches the plugin (0.5 is the default, a value is brought into range).
        let red = |p: &[f32]| {
            plugin
                .run_filter("red", &src, 4, 4, p, &Limits::default())
                .unwrap()[0]
        };
        assert_eq!(red(&[1.0]), 255);
        assert_eq!(red(&[0.0]), 0);
        assert_eq!(red(&[]), 127);
        assert_eq!(red(&[50.0]), 255, "above the maximum is cut to it");
        assert!(matches!(
            plugin.run_filter("nope", &src, 4, 4, &[], &Limits::default()),
            Err(PluginError::Invalid(_))
        ));
        assert!(
            plugin
                .run_filter("invert", &src[..8], 4, 4, &[], &Limits::default())
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_plugin_that_loops_forever_or_asks_for_too_much_is_stopped() {
        let root = scratch("limits");
        let dir = write_plugin(&root, "p", MANIFEST, WAT);
        let plugin = PluginHost::new().unwrap().load(&dir);
        let small = Limits {
            fuel_base: 2_000_000,
            fuel_per_pixel: 100,
            ..Limits::default()
        };
        let started = std::time::Instant::now();
        assert_eq!(
            plugin.run_filter("forever", &picture(), 4, 4, &[], &small),
            Err(PluginError::TooSlow)
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        let tiny_memory = Limits {
            memory_min: 4 * 1024 * 1024,
            memory_times_picture: 1,
            memory_max: 4 * 1024 * 1024,
            ..Limits::default()
        };
        // Growing memory past the limit simply fails inside the plugin, which then reports it.
        let r = plugin.run_filter("hog", &picture(), 4, 4, &[], &tiny_memory);
        assert_eq!(r, Err(PluginError::Failed(5)));
        assert_eq!(
            plugin.run_filter("error", &picture(), 4, 4, &[], &Limits::default()),
            Err(PluginError::Failed(7))
        );
        // A picture the memory limit cannot hold: the allocator says no and the call fails.
        let big = vec![0u8; 8 * 1024 * 1024];
        assert_eq!(
            plugin.run_filter("invert", &big, 2048, 1024, &[], &tiny_memory),
            Err(PluginError::TooBig)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn modules_that_break_the_rules_are_not_loaded() {
        let root = scratch("bad");
        let host = PluginHost::new().unwrap();
        let wants_outside = r#"(module (import "env" "open" (func))
            (memory (export "memory") 1) (func (export "nvp_abi_version") (result i32) i32.const 1)
            (func (export "nvp_alloc") (param i32) (result i32) i32.const 8))"#;
        let wrong_version = WAT.replace(
            "(func (export \"nvp_abi_version\") (result i32) i32.const 1)",
            "(func (export \"nvp_abi_version\") (result i32) i32.const 9)",
        );
        let no_alloc = r#"(module (memory (export "memory") 1)
            (func (export "nvp_abi_version") (result i32) i32.const 1))"#;
        let no_memory = r#"(module (func (export "nvp_abi_version") (result i32) i32.const 1)
            (func (export "nvp_alloc") (param i32) (result i32) i32.const 8))"#;
        let spins_at_start = r#"(module (memory (export "memory") 1)
            (func $spin (loop $l br $l)) (start $spin)
            (func (export "nvp_abi_version") (result i32) i32.const 1)
            (func (export "nvp_alloc") (param i32) (result i32) i32.const 8))"#;
        for (name, wat, word) in [
            ("outside", wants_outside.to_string(), "outside"),
            ("version", wrong_version, "version"),
            ("alloc", no_alloc.to_string(), "nvp_alloc"),
            ("memory", no_memory.to_string(), "memory"),
            ("spin", spins_at_start.to_string(), "too long"),
        ] {
            let dir = write_plugin(&root, name, MANIFEST, &wat);
            let p = host.load(&dir);
            match &p.status {
                Status::Failed(why) => assert!(why.contains(word), "{name}: {why}"),
                Status::Ready => panic!("{name} should not load"),
            }
            assert!(
                p.run_filter("invert", &picture(), 4, 4, &[], &Limits::default())
                    .is_err()
            );
        }
        // Not a module at all, a missing file, and a damaged manifest.
        let dir = root.join("junk");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), MANIFEST).unwrap();
        std::fs::write(dir.join("plugin.wasm"), b"not wasm").unwrap();
        assert!(matches!(host.load(&dir).status, Status::Failed(_)));
        std::fs::remove_file(dir.join("plugin.wasm")).unwrap();
        assert!(matches!(host.load(&dir).status, Status::Failed(_)));
        std::fs::write(dir.join("manifest.json"), "{}").unwrap();
        assert!(matches!(host.load(&dir).status, Status::Failed(_)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn version_2_modules_load_and_version_2_manifests_need_them() {
        let root = scratch("v2");
        let host = PluginHost::new().unwrap();
        let v2 = WAT.replace(
            "(func (export \"nvp_abi_version\") (result i32) i32.const 1)",
            "(func (export \"nvp_abi_version\") (result i32) i32.const 2)",
        );
        // A version 2 module with a version 1 manifest: loads, reports 2.
        let p = host.load(&write_plugin(&root, "two", MANIFEST, &v2));
        assert_eq!((p.is_ready(), p.abi), (true, 2), "{:?}", p.status);
        // A version 1 module still loads.
        let p = host.load(&write_plugin(&root, "one", MANIFEST, WAT));
        assert_eq!((p.is_ready(), p.abi), (true, 1), "{:?}", p.status);
        // A manifest asking for permissions needs a version 2 module.
        let wants = MANIFEST
            .replace("\"manifest_version\": 1", "\"manifest_version\": 2")
            .replace("\"filters\":", "\"permissions\": [\"edit\"], \"filters\":");
        let p = host.load(&write_plugin(&root, "asks", &wants, WAT));
        match &p.status {
            Status::Failed(why) => assert!(why.contains("version 2"), "{why}"),
            Status::Ready => panic!("a version 1 module cannot take permissions"),
        }
        let p = host.load(&write_plugin(&root, "asks2", &wants, &v2));
        assert!(p.is_ready(), "{:?}", p.status);
        assert_eq!(
            p.manifest.as_ref().unwrap().permissions,
            vec!["edit".to_string()]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_of_plugins_is_listed_and_a_repeated_id_is_refused() {
        let root = scratch("folder");
        write_plugin(&root, "a", MANIFEST, WAT);
        write_plugin(&root, "b", MANIFEST, WAT); // the same id
        std::fs::create_dir_all(root.join("not-a-plugin")).unwrap();
        std::fs::write(root.join("readme.txt"), "x").unwrap();
        let list = load_folder(&PluginHost::new().unwrap(), &root);
        assert_eq!(list.len(), 2);
        assert!(list[0].is_ready());
        assert!(matches!(&list[1].status, Status::Failed(w) if w.contains("test-plugin")));
        assert!(load_folder(&PluginHost::new().unwrap(), &root.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A plugin with two commands: 0 answers with a fixed list of operations, 1 hands back what it
    /// was given (so the input can be looked at), 2 answers with a pointer far outside its memory.
    const COMMAND_WAT: &str = r#"
    (module
      (memory (export "memory") 1)
      (data (i32.const 2048) "{\"message\":\"hello\",\"ops\":[{\"op\":\"rename\",\"layer\":3,\"name\":\"New\"}]}")
      (global $heap (mut i32) (i32.const 4096))
      (func (export "nvp_abi_version") (result i32) i32.const 1)
      (func (export "nvp_alloc") (param $len i32) (result i32)
        (local $p i32) (local $end i32)
        global.get $heap local.set $p
        local.get $p local.get $len i32.add local.set $end
        (block $done
          (loop $grow
            local.get $end memory.size i32.const 16 i32.shl i32.le_u br_if $done
            i32.const 1 memory.grow i32.const -1 i32.eq
            (if (then i32.const 0 return))
            br $grow))
        local.get $end global.set $heap
        local.get $p)
      (func (export "nvp_command") (param $index i32) (param $ptr i32) (param $len i32) (result i64)
        local.get $index i32.eqz
        (if (then i64.const 66 i64.const 32 i64.shl i64.const 2048 i64.or return))
        local.get $index i32.const 1 i32.eq
        (if (then local.get $len i64.extend_i32_u i64.const 32 i64.shl local.get $ptr i64.extend_i32_u i64.or return))
        i64.const 100 i64.const 32 i64.shl i64.const 4294967000 i64.or))"#;

    const COMMAND_MANIFEST: &str = r#"{
      "format": "norsevecpixel-plugin", "manifest_version": 1,
      "id": "cmd", "name": "Cmd", "version": "1.0", "wasm": "plugin.wasm",
      "commands": [{"id": "hello", "name": "Hello"}, {"id": "echo", "name": "Echo"}, {"id": "wild", "name": "Wild"}]
    }"#;

    #[test]
    fn a_command_is_given_the_input_and_its_answer_is_read_back() {
        let root = scratch("command");
        let dir = write_plugin(&root, "p", COMMAND_MANIFEST, COMMAND_WAT);
        let plugin = PluginHost::new().unwrap().load(&dir);
        assert_eq!(plugin.status, Status::Ready, "{:?}", plugin.status);
        let limits = Limits::default();
        let answer = plugin.run_command("hello", b"{}", &limits).unwrap();
        let reply = crate::command::parse_reply(&answer).unwrap();
        assert_eq!(reply.message.as_deref(), Some("hello"));
        assert_eq!(reply.ops.len(), 1);
        let input = br#"{"abi":1,"command":"echo"}"#;
        assert_eq!(plugin.run_command("echo", input, &limits).unwrap(), input);
        assert!(matches!(
            plugin.run_command("wild", b"{}", &limits),
            Err(PluginError::BadMemory(_))
        ));
        assert!(plugin.run_command("nope", b"{}", &limits).is_err());
        // A manifest that promises a command the module does not have is refused at load.
        let dir = write_plugin(&root, "q", COMMAND_MANIFEST, WAT);
        assert!(
            matches!(PluginHost::new().unwrap().load(&dir).status, Status::Failed(w) if w.contains("nvp_command"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A format plugin: "reading" any file gives a 2 x 2 picture (red, green, blue, white) from
    /// a data segment; "writing" gives back the picture's pixels with a 4 byte header "XYZ" + 1.
    const FORMAT_WAT: &str = r#"
    (module
      (memory (export "memory") 1)
      (data (i32.const 2048) "\02\00\00\00\02\00\00\00\ff\00\00\ff\00\ff\00\ff\00\00\ff\ff\ff\ff\ff\ff")
      (data (i32.const 3000) "XYZ\01")
      (global $heap (mut i32) (i32.const 8192))
      (func (export "nvp_abi_version") (result i32) i32.const 1)
      (func (export "nvp_alloc") (param $len i32) (result i32)
        (local $p i32) (local $end i32)
        global.get $heap local.set $p
        local.get $p local.get $len i32.add local.set $end
        (block $done
          (loop $grow
            local.get $end memory.size i32.const 16 i32.shl i32.le_u br_if $done
            i32.const 1 memory.grow i32.const -1 i32.eq
            (if (then i32.const 0 return))
            br $grow))
        local.get $end global.set $heap
        local.get $p)
      (func (export "nvp_import") (param $index i32) (param $ptr i32) (param $len i32) (result i64)
        ;; a file that starts with "BAD" cannot be read
        local.get $ptr i32.load8_u i32.const 66 i32.eq
        (if (then i64.const 0 return))
        i64.const 24 i64.const 32 i64.shl i64.const 2048 i64.or)
      (func (export "nvp_export") (param $index i32) (param $ptr i32) (param $w i32) (param $h i32) (param $pp i32) (param $pl i32) (result i64)
        ;; the picture's own bytes are the file (the header is not added: keep it simple)
        local.get $w local.get $h i32.mul i32.const 2 i32.shl i64.extend_i32_u i64.const 32 i64.shl
        local.get $ptr i64.extend_i32_u i64.or))"#;

    const FORMAT_MANIFEST: &str = r#"{
      "format": "norsevecpixel-plugin", "manifest_version": 1,
      "id": "xyz", "name": "XYZ format", "version": "1", "wasm": "plugin.wasm",
      "formats": [{"id": "xyz", "name": "XYZ picture", "extensions": [".XYZ", "xy"], "import": true, "export": true}]
    }"#;

    #[test]
    fn a_format_plugin_reads_and_writes_files() {
        let root = scratch("format");
        let dir = write_plugin(&root, "p", FORMAT_MANIFEST, FORMAT_WAT);
        let plugin = PluginHost::new().unwrap().load(&dir);
        assert_eq!(plugin.status, Status::Ready, "{:?}", plugin.status);
        let m = plugin.manifest.as_ref().unwrap();
        assert_eq!(
            m.formats[0].extensions,
            ["xyz", "xy"],
            "dots dropped, lower case"
        );
        let img = plugin
            .run_import("xyz", b"anything", &Limits::for_import())
            .unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(&img.rgba[..8], &[255, 0, 0, 255, 0, 255, 0, 255]);
        assert!(
            plugin
                .run_import("xyz", b"BAD file", &Limits::for_import())
                .is_err()
        );
        assert!(
            plugin
                .run_import("nope", b"x", &Limits::for_import())
                .is_err()
        );
        let pic = picture();
        let file = plugin
            .run_export("xyz", &pic, 4, 4, &[], &Limits::default())
            .unwrap();
        assert_eq!(file, pic);
        assert!(
            plugin
                .run_export("xyz", &pic[..8], 4, 4, &[], &Limits::default())
                .is_err()
        );
        // A manifest that promises more than the module has is refused at load.
        let dir = write_plugin(&root, "q", FORMAT_MANIFEST, WAT);
        let st = PluginHost::new().unwrap().load(&dir).status;
        assert!(matches!(st, Status::Failed(w) if w.contains("nvp_import")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn formats_in_a_manifest_are_checked() {
        let with = |formats: &str| {
            FORMAT_MANIFEST.replace(
                r#""formats": [{"id": "xyz", "name": "XYZ picture", "extensions": [".XYZ", "xy"], "import": true, "export": true}]"#,
                &format!(r#""formats": {formats}"#),
            )
        };
        for bad in [
            r#"[{"id": "a", "name": "A", "extensions": [], "import": true}]"#,
            r#"[{"id": "a", "name": "A", "extensions": ["x/y"], "import": true}]"#,
            r#"[{"id": "a", "name": "A", "extensions": ["x"]}]"#,
            r#"[{"id": "a", "name": "A", "extensions": ["x"], "import": true}, {"id": "a", "name": "B", "extensions": ["y"], "export": true}]"#,
        ] {
            assert!(crate::Manifest::parse(&with(bad)).is_err(), "{bad}");
        }
    }
}
