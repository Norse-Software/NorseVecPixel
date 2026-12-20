//! The plumbing between the program and a [`Plugin`]: raw memory in, raw memory out. Plugin
//! authors do not call these; `export_plugin!` does. They take addresses as `usize` so they can
//! be tested on a normal computer, where addresses are bigger than WebAssembly's 32 bits.

use crate::{CommandInput, Plugin, ai, command::Reply};
use std::cell::RefCell;

/// The interface version the SDK speaks (2: commands may read pixels and contents and answer
/// with calls). Manifests of version 1 still work with it.
pub const ABI_VERSION: i32 = 2;

/// A picture to change in place: RGBA8, sRGB, straight (not premultiplied) alpha, row by row.
pub struct Image<'a> {
    pub width: u32,
    pub height: u32,
    pub data: &'a mut [u8],
}

impl Image<'_> {
    /// Calls `f` with each pixel as `[r, g, b, a]`.
    pub fn for_each_pixel(&mut self, mut f: impl FnMut(&mut [u8; 4])) {
        for px in self.data.chunks_exact_mut(4) {
            if let Ok(px) = <&mut [u8; 4]>::try_from(px) {
                f(px);
            }
        }
    }
}

/// A whole picture (for file formats).
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes of RGBA8.
    pub rgba: Vec<u8>,
}

thread_local! {
    /// The answer being handed back (the program reads it right after the call).
    static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Room for `len` bytes that the program fills in; `0` when there is none.
pub fn alloc(len: usize) -> usize {
    let mut v: Vec<u8> = Vec::new();
    if v.try_reserve_exact(len.max(1)).is_err() {
        return 0;
    }
    v.resize(len.max(1), 0);
    // The program starts a fresh instance for every call, so the memory is simply kept.
    v.leak().as_mut_ptr() as usize
}

fn input<'a>(ptr: usize, len: usize) -> &'a [u8] {
    if ptr == 0 || len == 0 {
        return &[];
    }
    // SAFETY (the one place memory is read): the program wrote `len` bytes at `ptr` after
    // `nvp_alloc`, and nothing else uses them during the call.
    unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }
}

fn params<'a>(ptr: usize, count: usize) -> Vec<f32> {
    input(ptr, count.saturating_mul(4))
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

pub fn call_filter<P: Plugin>(
    p: &mut P,
    index: usize,
    ptr: usize,
    width: u32,
    height: u32,
    params_ptr: usize,
    param_count: usize,
) -> i32 {
    let len = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if ptr == 0 || len == 0 {
        return 2;
    }
    // SAFETY: the program gave `width * height * 4` writable bytes at `ptr` for this call.
    let data = unsafe { std::slice::from_raw_parts_mut(ptr as *mut u8, len) };
    let mut image = Image {
        width,
        height,
        data,
    };
    match p.filter(index, &mut image, &params(params_ptr, param_count)) {
        Ok(()) => 0,
        Err(code) => {
            if code == 0 {
                1
            } else {
                code
            }
        }
    }
}

/// Keeps `bytes` as the answer; returns where it is.
fn give(bytes: Vec<u8>) -> Option<(usize, usize)> {
    if bytes.is_empty() {
        return None;
    }
    OUT.with(|o| {
        let mut o = o.borrow_mut();
        *o = bytes;
        Some((o.as_ptr() as usize, o.len()))
    })
}

/// `(len << 32) | ptr`, or 0 for no answer.
pub fn pack(answer: Option<(usize, usize)>) -> i64 {
    match answer {
        Some((ptr, len)) if len > 0 && len <= u32::MAX as usize => {
            (((len as u64) << 32) | (ptr as u32 as u64)) as i64
        }
        _ => 0,
    }
}

fn json_or_error<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("could not read the input: {e}"))
}

pub fn call_command<P: Plugin>(
    p: &mut P,
    index: usize,
    ptr: usize,
    len: usize,
) -> Option<(usize, usize)> {
    let reply = match json_or_error::<CommandInput>(input(ptr, len)) {
        Ok(i) => p.command(index, &i),
        Err(e) => Reply::error(&e),
    };
    give(reply.to_json().into_bytes())
}

pub fn call_import<P: Plugin>(
    p: &mut P,
    index: usize,
    ptr: usize,
    len: usize,
) -> Option<(usize, usize)> {
    let pic = p.import(index, input(ptr, len))?;
    if pic.rgba.len() != (pic.width as usize) * (pic.height as usize) * 4 {
        return None;
    }
    let mut out = Vec::with_capacity(8 + pic.rgba.len());
    out.extend_from_slice(&pic.width.to_le_bytes());
    out.extend_from_slice(&pic.height.to_le_bytes());
    out.extend_from_slice(&pic.rgba);
    give(out)
}

pub fn call_export<P: Plugin>(
    p: &mut P,
    index: usize,
    ptr: usize,
    width: u32,
    height: u32,
    params_ptr: usize,
    param_count: usize,
) -> Option<(usize, usize)> {
    let len = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    let pic = Picture {
        width,
        height,
        rgba: input(ptr, len).to_vec(),
    };
    give(p.export(index, &pic, &params(params_ptr, param_count))?)
}

pub fn call_ai_build<P: Plugin>(
    p: &mut P,
    index: usize,
    ptr: usize,
    len: usize,
) -> Option<(usize, usize)> {
    let out = match json_or_error::<ai::BuildInput>(input(ptr, len)) {
        Ok(i) => p.ai_build(index, &i),
        Err(e) => ai::BuildOutput::error(&e),
    };
    give(serde_json::to_vec(&out).ok()?)
}

pub fn call_ai_parse<P: Plugin>(
    p: &mut P,
    index: usize,
    ptr: usize,
    len: usize,
) -> Option<(usize, usize)> {
    let out = match json_or_error::<ai::ParseInput>(input(ptr, len)) {
        Ok(i) => p.ai_parse(index, &i),
        Err(e) => ai::ParseOutput::error(&e),
    };
    give(serde_json::to_vec(&out).ok()?)
}
