//! The AI image window: choose a service, keep its key, write what the picture should show,
//! confirm what is sent, and get the result as a new layer. The services themselves are in the
//! `nvp-ai` crate; nothing is sent before the confirmation window's Send button is pressed.

use crate::theme::FieldExt as _;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use nvp_ai::{
    Action, AiError, AiRequest, Answer, EditKind, KeyStore, ProviderConfig, Transport, provider,
    providers,
};

use crate::app::Ui;
use crate::settings::AI_SIZES;
use crate::theme::Named;

/// The most pixels an answer may have before it is refused (a decoded 40 MP picture is 160 MB).
const MAX_RESULT_PIXELS: u64 = 40_000_000;

/// What the confirmation window shows and Send runs.
pub(crate) struct Confirm {
    pub(crate) provider_id: String,
    pub(crate) config: ProviderConfig,
    pub(crate) request: AiRequest,
    pub(crate) host: String,
    pub(crate) kind: JobKind,
    /// A small copy of the picture that is sent, shown in the confirmation window.
    pub(crate) preview: Option<(egui::ColorImage, Option<egui::TextureHandle>)>,
    /// What the picture is, in words ("the layer \"Photo\"") for the confirmation window.
    pub(crate) subject: String,
    /// How many requests Send makes (1 to `MAX_VARIATIONS`; only new pictures can be several).
    pub(crate) count: u32,
}

/// The most variations one confirmation can send.
pub(crate) const MAX_VARIATIONS: u32 = 4;

/// A search for installed models: the service it is for, and where the answer will come.
type ModelsJob = (String, Receiver<Result<Vec<String>, AiError>>);

/// One request of a job.
struct Run {
    rx: Receiver<Result<Answer, AiError>>,
    result: Option<Result<Answer, AiError>>,
}

/// Requests on their way (one, or the variations of one confirmation): what the answers are
/// for and what the progress card shows. Dropping the job (Cancel) drops the receivers, so
/// nothing that arrives later is applied.
pub(crate) struct Job {
    runs: Vec<Run>,
    kind: JobKind,
    started: std::time::Instant,
    service: String,
    host: String,
    model: String,
    action: String,
    prompt: String,
    provider_id: String,
}

/// What the answer is for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum JobKind {
    /// A new picture: it becomes a new layer.
    Picture,
    /// The background of a layer was removed: the answer's transparency becomes the layer's mask.
    RemoveBackground(Cutout),
    /// A picture was sent to be described; the words are shown in a window.
    /// A picture edit (see `aiedit`): the answer becomes a new layer.
    Edit(crate::aiedit::EditPlace),
    Describe {
        /// What was sent ("the layer \"Photo\"", "the whole picture"), for the messages.
        what: String,
    },
}

/// The question that is asked about a picture unless the user changes it.
const DEFAULT_QUESTION: &str = "Describe this picture in two or three sentences. Then give a short alt text (one line) and a suggested file name.";

/// The longest side of a picture sent to be described (the services scale larger ones anyway).
const DESCRIBE_SIDE: u32 = 1568;

/// The part of a pixel layer that was sent: its picture's content box, in the layer's own pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cutout {
    layer: nvp_core::LayerId,
    /// x0, y0, x1, y1 (end exclusive).
    rect: (u32, u32, u32, u32),
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub prompt: String,
    key_input: String,
    confirm: Option<Confirm>,
    pub(crate) job: Option<Job>,
    /// What to ask about a picture (empty = the default question).
    question: String,
    /// The last description and the window that shows it.
    described: Option<String>,
    /// Installed models found by "Find models", per service, and the search going on.
    models: std::collections::BTreeMap<String, Vec<String>>,
    models_job: Option<ModelsJob>,
    /// The model chosen in the list of installed ones.
    picked: Option<String>,
    /// Pixels to draw on beyond a layer's edges: left, right, top, bottom.
    pub(crate) extend: [u32; 4],
    /// How many variations Generate asks for (0 is read as 1).
    pub(crate) variations: u32,
    /// The history and the prompt library (files in the config folder).
    pub(crate) store: crate::aistore::Store,
    /// Results of this session that "Place again" can use: (history id, picture).
    kept: Vec<(u64, Arc<nvp_io::Rgba8Image>)>,
    /// Thumbnail textures of the history rows.
    thumbs: std::collections::HashMap<u64, egui::TextureHandle>,
    /// The saved prompt chosen in the list, the name typed for a new one or a rename.
    prompt_pick: Option<String>,
    prompt_name: String,
}

/// The most pixels the results kept for "Place again" may have together.
const KEEP_PIXELS: u64 = 48_000_000;
/// The most results kept for "Place again".
const KEEP_COUNT: usize = 12;

impl State {
    /// For agents: what the AI part is doing (idle, confirming, working) and the last words
    /// a service wrote about a picture.
    pub(crate) fn api_state(&self) -> (&'static str, Option<&str>) {
        let state = if self.confirm.is_some() {
            "confirming"
        } else if self.job.is_some() {
            "working"
        } else {
            "idle"
        };
        (state, self.described.as_deref())
    }

    /// The number of variations asked for, 1 to `MAX_VARIATIONS`.
    pub(crate) fn variation_count(&self) -> u32 {
        self.variations.clamp(1, MAX_VARIATIONS)
    }

    /// A running request that never answers, so the progress card can be looked at (tests).
    #[cfg(test)]
    pub(crate) fn show_progress_for_test(&mut self) {
        let (_, rx) = channel();
        self.job = Some(Job {
            runs: vec![Run { rx, result: None }],
            kind: JobKind::Picture,
            started: std::time::Instant::now(),
            service: "Service".into(),
            host: "api.example.com".into(),
            model: "model".into(),
            action: "Picture".into(),
            prompt: "a fox".into(),
            provider_id: "openai".into(),
        });
    }

    pub(crate) fn is_kept(&self, id: u64) -> bool {
        self.kept.iter().any(|(k, _)| *k == id)
    }

    pub(crate) fn delete_history_entry(&mut self, id: u64) -> bool {
        self.kept.retain(|(k, _)| *k != id);
        self.thumbs.remove(&id);
        self.store.delete_entry(id)
    }

    pub(crate) fn clear_history(&mut self) {
        self.kept.clear();
        self.thumbs.clear();
        self.store.clear_history();
    }

    /// Remembers a result picture for "Place again" (the oldest go when too many or too big).
    fn keep(&mut self, id: u64, img: nvp_io::Rgba8Image) {
        self.kept.push((id, Arc::new(img)));
        let px = |l: &[(u64, Arc<nvp_io::Rgba8Image>)]| {
            l.iter()
                .map(|(_, i)| u64::from(i.width) * u64::from(i.height))
                .sum::<u64>()
        };
        while self.kept.len() > KEEP_COUNT || (self.kept.len() > 1 && px(&self.kept) > KEEP_PIXELS)
        {
            self.kept.remove(0);
        }
    }

    /// Shows the confirmation window for a prepared request (the person decides).
    pub(crate) fn ask(&mut self, c: Confirm) {
        self.confirm = Some(c);
    }

    /// The text in the AI window, trimmed.
    pub(crate) fn prompt_text(&self) -> String {
        self.prompt.trim().to_string()
    }
}

/// The key store and the network sender, supplied by the program.
pub struct Services {
    pub keys: Arc<dyn KeyStore>,
    pub net: Arc<dyn Transport>,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            keys: nvp_ai::system_keys(),
            net: Arc::new(nvp_ai::Network::new()),
        }
    }
}

/// The part of an address between `://` and the next `/`.
pub(crate) fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split('/').next().unwrap_or(rest).to_string()
}

impl Ui {
    /// Asks the service which models it has (on a thread).
    fn ai_find_models(&mut self) {
        let id = self.settings.ai_provider.clone();
        let (Some(p), Some(config)) = (provider(&id), self.ai_config(&id)) else {
            return;
        };
        let key = self.ai_services.keys.get(&id).ok().flatten();
        let net = Arc::clone(&self.ai_services.net);
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("ai-models".into())
            .spawn(move || {
                let _ = tx.send(nvp_ai::list_models(&*p, &config, key.as_deref(), &*net));
            });
        match spawned {
            Ok(_) => self.ai.models_job = Some((id, rx)),
            Err(e) => self.message = Some(format!("Could not start: {e}")),
        }
    }

    /// Takes in the list of models when it has come.
    fn ai_poll_models(&mut self) {
        let Some((_, rx)) = &self.ai.models_job else {
            return;
        };
        let Ok(result) = rx.try_recv() else { return };
        let Some((id, _)) = self.ai.models_job.take() else {
            return;
        };
        match result {
            Ok(list) if list.is_empty() => {
                self.message = Some("The service has no models to list (is one installed?)".into());
            }
            Ok(list) => {
                self.message = Some(format!("{} model(s) found", list.len()));
                self.ai.models.insert(id, list);
            }
            Err(e) => self.message = Some(format!("Could not list the models: {e}")),
        }
    }

    /// Uses the workflow file at `path` for the chosen service.
    pub fn choose_ai_workflow(&mut self, path: &std::path::Path) -> Result<String, String> {
        let text = read_workflow(path)?;
        nvp_ai::comfyui::check_workflow(&text).map_err(|e| e.to_string())?;
        let mut s = self.settings.clone();
        s.ai_workflows
            .insert(self.settings.ai_provider.clone(), path.to_path_buf());
        self.set_preferences(s);
        Ok(format!("Workflow {}", path.display()))
    }

    /// Address and model for a service: the user's, else the defaults.
    pub fn ai_config(&self, id: &str) -> Option<ProviderConfig> {
        let p = provider(id)?;
        let mut c = ProviderConfig::defaults(p.info());
        if let Some(e) = self.settings.ai_endpoints.get(id).filter(|e| !e.is_empty()) {
            c.endpoint = e.clone();
        }
        if let Some(m) = self.settings.ai_models.get(id).filter(|m| !m.is_empty()) {
            c.model = m.clone();
        }
        if let Some(m) = self
            .settings
            .ai_vision_models
            .get(id)
            .filter(|m| !m.is_empty())
        {
            c.vision_model = m.clone();
        }
        Some(c)
    }

    /// Runs the confirmed request in the background (`c.count` requests for variations).
    pub(crate) fn ai_send(&mut self, c: Confirm) {
        if provider(&c.provider_id).is_none() {
            self.message = Some("That service is not known".into());
            return;
        }
        let key = match self.ai_services.keys.get(&c.provider_id) {
            Ok(k) => k,
            Err(e) => {
                self.message = Some(format!("The key could not be read: {e}"));
                return;
            }
        };
        let count = if c.kind == JobKind::Picture {
            c.count.clamp(1, MAX_VARIATIONS)
        } else {
            1
        };
        let mut runs = Vec::new();
        for n in 0..count {
            let Some(p) = provider(&c.provider_id) else {
                break;
            };
            let net = Arc::clone(&self.ai_services.net);
            let (config, request, key) = (c.config.clone(), c.request.clone(), key.clone());
            let (tx, rx) = channel();
            let spawned = std::thread::Builder::new()
                .name(format!("ai-{n}"))
                .spawn(move || {
                    let result = nvp_ai::run_any(&*p, &config, key.as_deref(), &request, &*net);
                    let _ = tx.send(result);
                });
            match spawned {
                Ok(_) => runs.push(Run { rx, result: None }),
                Err(e) => {
                    self.message = Some(format!("Could not start: {e}"));
                    break;
                }
            }
        }
        if runs.is_empty() {
            return;
        }
        let service = provider(&c.provider_id)
            .map_or_else(|| c.provider_id.clone(), |p| p.info().name.to_string());
        let model = match &c.request {
            AiRequest::DescribeImage { .. } => c.config.vision_model.clone(),
            _ => c.config.model.clone(),
        };
        self.ai.job = Some(Job {
            runs,
            action: action_label(&c.kind, &c.request),
            prompt: request_text(&c.request),
            kind: c.kind,
            started: std::time::Instant::now(),
            service,
            host: c.host,
            model,
            provider_id: c.provider_id,
        });
        self.message = Some("Waiting for the picture...".into());
    }

    /// Stops waiting for the running request(s): nothing that arrives later is applied. The
    /// service may still finish (and bill) what it was already given; the message says so.
    pub(crate) fn ai_cancel(&mut self) {
        let Some(job) = self.ai.job.take() else {
            return;
        };
        for _ in 0..job.runs.len() {
            self.ai_note(&job, crate::aistore::Status::Cancelled, None);
        }
        self.message = Some(
            "Stopped waiting. A request that was already sent may still finish at the service."
                .into(),
        );
    }

    /// Writes one history entry for a request of `job`; returns its id.
    fn ai_note(
        &mut self,
        job: &Job,
        status: crate::aistore::Status,
        thumb: Option<crate::aistore::Thumb>,
    ) -> u64 {
        self.ai.store.add_entry(crate::aistore::Entry {
            id: 0,
            provider: job.provider_id.clone(),
            model: job.model.clone(),
            action: job.action.clone(),
            prompt: job.prompt.clone(),
            time: crate::aistore::now(),
            status,
            thumb,
        })
    }

    /// Puts a kept result of the history in the document again, as a new layer.
    pub(crate) fn ai_place_again(&mut self, entry: u64) -> Result<(), String> {
        let Some((_, img)) = self.ai.kept.iter().find(|(id, _)| *id == entry) else {
            return Err(
                "That picture is not kept any more (only this session's results are)".into(),
            );
        };
        let (img, _) = crate::aistore::copy_image(img).fit_within(self.gpu_max_side);
        if self.has_document {
            self.place_image("AI image".into(), img);
        } else {
            self.open_image(img);
        }
        Ok(())
    }

    /// Takes in the answers when all have come: pictures become new layers (the variations of
    /// one confirmation in ONE undo step), words open in the description window. Returns true
    /// while still waiting.
    pub(crate) fn ai_poll(&mut self) -> bool {
        let Some(job) = self.ai.job.as_mut() else {
            return false;
        };
        for run in &mut job.runs {
            if run.result.is_none() {
                match run.rx.try_recv() {
                    Ok(r) => run.result = Some(r),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        run.result = Some(Err(AiError::Network(
                            "the request stopped without an answer".into(),
                        )));
                    }
                }
            }
        }
        if job.runs.iter().any(|r| r.result.is_none()) {
            return true;
        }
        if let Some(job) = self.ai.job.take() {
            self.ai_finish(job);
        }
        false
    }

    fn ai_finish(&mut self, mut job: Job) {
        use crate::aistore::{Status, Thumb};
        let total = job.runs.len();
        let before = self.history.len();
        let (mut placed, mut failed) = (0usize, 0usize);
        let mut last_error = String::new();
        let results: Vec<_> = job
            .runs
            .iter_mut()
            .filter_map(|r| r.result.take())
            .collect();
        for (n, result) in results.into_iter().enumerate() {
            match result {
                Ok(Answer::Text(text)) => {
                    self.ai.described = Some(text);
                    self.message = Some("The description is ready".into());
                    self.ai_note(&job, Status::Done, None);
                    placed += 1;
                }
                Ok(Answer::Image(bytes)) => {
                    match nvp_io::decode_image_bytes(&bytes, MAX_RESULT_PIXELS) {
                        Ok(img) => {
                            let thumb = Thumb::of(&img);
                            match &job.kind {
                                JobKind::RemoveBackground(cut) => self.apply_cutout(cut, &img),
                                JobKind::Edit(place) => self.apply_edit_result(place, &img),
                                _ => {
                                    let (shown, _) = crate::aistore::copy_image(&img)
                                        .fit_within(self.gpu_max_side);
                                    let name = if total > 1 {
                                        format!("AI image {}", n + 1)
                                    } else {
                                        "AI image".to_string()
                                    };
                                    if self.has_document {
                                        self.place_image(name, shown);
                                    } else {
                                        self.open_image(shown);
                                    }
                                }
                            }
                            let id = self.ai_note(&job, Status::Done, thumb);
                            if matches!(job.kind, JobKind::Picture | JobKind::Edit(_)) {
                                self.ai.keep(id, img);
                            }
                            placed += 1;
                        }
                        Err(e) => {
                            failed += 1;
                            last_error = format!("The picture could not be read: {e}");
                            self.ai_note(&job, Status::Failed(last_error.clone()), None);
                        }
                    }
                }
                Err(e) => {
                    failed += 1;
                    last_error = format!("AI image failed: {e}");
                    self.ai_note(&job, Status::Failed(e.to_string()), None);
                }
            }
        }
        if matches!(job.kind, JobKind::Picture) && total > 1 {
            self.fold_steps(before, "AI pictures");
        }
        if failed > 0 {
            self.message = Some(if placed == 0 {
                last_error
            } else {
                format!("{placed} of {total} AI results arrived; {failed} failed ({last_error})")
            });
        } else if matches!(job.kind, JobKind::Picture) {
            self.message = Some(if total > 1 {
                format!("{total} AI pictures are new layers (one undo step)")
            } else {
                "The AI picture is a new layer".into()
            });
        }
    }
}

/// The kind of request in the history's words.
fn action_label(kind: &JobKind, request: &AiRequest) -> String {
    match (kind, request) {
        (JobKind::Picture, _) => "Picture".into(),
        (JobKind::RemoveBackground(_), _) => "Remove background".into(),
        (JobKind::Describe { .. }, _) => "Describe".into(),
        (JobKind::Edit(_), AiRequest::Edit(e)) => e.kind.action().label().into(),
        (JobKind::Edit(_), _) => "Edit".into(),
    }
}

/// The text a request carries (the prompt, the instruction or the question).
fn request_text(request: &AiRequest) -> String {
    match request {
        AiRequest::TextToImage { prompt, .. } => prompt.clone(),
        AiRequest::DescribeImage { question, .. } => question.clone(),
        AiRequest::Edit(e) => e.prompt.clone(),
        _ => String::new(),
    }
}

/// Linear straight-alpha pixels as an 8-bit picture.
pub(crate) fn rgba_of(w: u32, h: u32, px: &[[f32; 4]]) -> nvp_io::Rgba8Image {
    let mut data = Vec::with_capacity(px.len() * 4);
    for p in px {
        data.extend_from_slice(&nvp_color::linear_to_rgba8(*p));
    }
    nvp_io::Rgba8Image {
        width: w,
        height: h,
        data,
        source_profile: None,
    }
}

/// The text of a workflow file (not bigger than a megabyte).
fn read_workflow(path: &std::path::Path) -> Result<String, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > nvp_ai::comfyui::MAX_WORKFLOW_BYTES as u64 {
        return Err("the workflow file is too big".into());
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// The alpha of `img` laid over a `w` x `h` area (bilinear), one value per pixel row by row.
fn alpha_resized(img: &nvp_io::Rgba8Image, w: u32, h: u32) -> Vec<u8> {
    let (iw, ih) = (img.width as usize, img.height as usize);
    let at = |x: usize, y: usize| f32::from(img.data[(y * iw + x) * 4 + 3]);
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let fy = ((y as f32 + 0.5) * ih as f32 / h as f32 - 0.5).clamp(0.0, ih as f32 - 1.0);
        let (y0, ay) = (fy.floor() as usize, fy.fract());
        let y1 = (y0 + 1).min(ih - 1);
        for x in 0..w {
            let fx = ((x as f32 + 0.5) * iw as f32 / w as f32 - 0.5).clamp(0.0, iw as f32 - 1.0);
            let (x0, ax) = (fx.floor() as usize, fx.fract());
            let x1 = (x0 + 1).min(iw - 1);
            let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * ax;
            let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * ax;
            out.push((top + (bottom - top) * ay).round().clamp(0.0, 255.0) as u8);
        }
    }
    out
}

impl Ui {
    /// The layer the background can be removed from, or why not.
    fn cutout_layer(&self) -> Result<nvp_core::LayerId, String> {
        let id = self.selected.ok_or("Select a layer first")?;
        let layer = self.doc.layer(id).ok_or("Select a layer first")?;
        if layer.kind != nvp_core::LayerKind::Pixel
            || self.doc.text(id).is_some()
            || self.doc.vector(id).is_some()
            || self.doc.table(id).is_some()
            || self.doc.imageframe(id).is_some()
        {
            return Err("Only a layer of pixels works (rasterise a shape or text first)".into());
        }
        if self.doc.warp(id).is_some() {
            return Err("Apply the warp of this layer first".into());
        }
        if self.doc.mask(id).is_some() {
            return Err(
                "This layer already has a mask: delete it first, the new one replaces it".into(),
            );
        }
        Ok(id)
    }

    /// Whether the "remove background" button can be used now.
    fn can_cutout(&self) -> bool {
        self.cutout_layer().is_ok()
    }

    /// Makes the confirmation for removing the background of the selected layer: the picture of
    /// the layer's content, as it will be sent.
    pub(crate) fn prepare_cutout(&mut self) -> Option<Confirm> {
        let id = match self.cutout_layer() {
            Ok(id) => id,
            Err(e) => {
                self.message = Some(e);
                return None;
            }
        };
        let img = self.doc.pixels(id)?;
        let Some((x0, y0, x1, y1)) = img.content_bounds() else {
            self.message = Some("The layer is empty".into());
            return None;
        };
        let (w, h) = (x1 - x0, y1 - y0);
        if w.min(h) < nvp_ai::stability::MIN_SIDE {
            self.message = Some(format!(
                "The picture is too small: both sides must be at least {} px",
                nvp_ai::stability::MIN_SIDE
            ));
            return None;
        }
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                data.extend_from_slice(&img.pixel(x, y));
            }
        }
        let cut = nvp_io::Rgba8Image {
            width: w,
            height: h,
            data,
            source_profile: None,
        };
        let (sent, _) = cut.fit_within(nvp_ai::stability::MAX_SIDE);
        let png = match nvp_io::encode_png(&sent) {
            Ok(p) => p,
            Err(e) => {
                self.message = Some(format!("The picture could not be prepared: {e}"));
                return None;
            }
        };
        let (small, _) = sent.fit_within(160);
        let preview = egui::ColorImage::from_rgba_unmultiplied(
            [small.width as usize, small.height as usize],
            &small.data,
        );
        let provider_id = self.settings.ai_provider.clone();
        let config = self.ai_config(&provider_id)?;
        Some(Confirm {
            host: host_of(&config.endpoint),
            provider_id,
            config,
            request: AiRequest::RemoveBackground { png },
            kind: JobKind::RemoveBackground(Cutout {
                layer: id,
                rect: (x0, y0, x1, y1),
            }),
            preview: Some((preview, None)),
            subject: String::new(),
            count: 1,
        })
    }

    /// The question to ask about a picture.
    fn describe_question(&self) -> String {
        let q = self.ai.question.trim();
        if q.is_empty() {
            DEFAULT_QUESTION.to_string()
        } else {
            q.to_string()
        }
    }

    /// The confirmation for describing `picture` (what the user is told it is: `what`).
    fn prepare_describe(&mut self, picture: nvp_io::Rgba8Image, what: String) -> Option<Confirm> {
        let (sent, _) = picture.fit_within(DESCRIBE_SIDE);
        let png = match nvp_io::encode_png(&sent) {
            Ok(p) => p,
            Err(e) => {
                self.message = Some(format!("The picture could not be prepared: {e}"));
                return None;
            }
        };
        let (small, _) = sent.fit_within(160);
        let preview = egui::ColorImage::from_rgba_unmultiplied(
            [small.width as usize, small.height as usize],
            &small.data,
        );
        let provider_id = self.settings.ai_provider.clone();
        let config = self.ai_config(&provider_id)?;
        Some(Confirm {
            host: host_of(&config.endpoint),
            provider_id,
            config,
            request: AiRequest::DescribeImage {
                png,
                question: self.describe_question(),
            },
            kind: JobKind::Describe { what },
            preview: Some((preview, None)),
            subject: String::new(),
            count: 1,
        })
    }

    /// Describe the selected layer: its picture as it looks on the page (transform, effects),
    /// cut to its own bounds, on white.
    pub(crate) fn prepare_describe_layer(&mut self) -> Option<Confirm> {
        let Some(id) = self.selected else {
            self.message = Some("Select a layer first".into());
            return None;
        };
        let name = self.doc.layer(id)?.name.clone();
        let Some(b) = self.doc.canvas_bounds(id) else {
            self.message = Some("The layer has nothing to describe".into());
            return None;
        };
        let (cw, ch) = self.doc.canvas_size();
        let (x0, y0) = (b.x0.floor().max(0.0) as i32, b.y0.floor().max(0.0) as i32);
        let (x1, y1) = (
            (b.x1.ceil() as i64).clamp(0, i64::from(cw)) as i32,
            (b.y1.ceil() as i64).clamp(0, i64::from(ch)) as i32,
        );
        if x1 <= x0 || y1 <= y0 {
            self.message = Some("The layer is outside the page".into());
            return None;
        }
        let mut shown = self.doc.clone();
        if let Some(l) = shown.layer_mut(id) {
            l.visible = true;
        }
        let alone = nvp_raster::composite_layers(&shown, &[id]);
        let straight: Vec<[f32; 4]> = alone
            .iter()
            .map(|q| {
                if q[3] <= 1e-6 {
                    [0.0; 4]
                } else {
                    [q[0] / q[3], q[1] / q[3], q[2] / q[3], q[3]]
                }
            })
            .collect();
        let rect = (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
        let (w, h, mut px) = nvp_raster::crop_scale(&straight, cw, ch, rect, 1.0, 16384)?;
        nvp_raster::flatten_on_in(&mut px, [255, 255, 255], self.doc.blend_space());
        self.prepare_describe(rgba_of(w, h, &px), format!("the layer \"{name}\""))
    }

    /// Describe the whole picture as it is composed, on white.
    pub(crate) fn prepare_describe_page(&mut self) -> Option<Confirm> {
        let (w, h) = self.doc.canvas_size();
        let mut px = nvp_raster::composite_document(&self.doc);
        nvp_raster::flatten_on_in(&mut px, [255, 255, 255], self.doc.blend_space());
        self.prepare_describe(rgba_of(w, h, &px), "the whole picture".into())
    }

    /// The answer's transparency becomes the layer's mask (one undo step).
    fn apply_cutout(&mut self, cut: &Cutout, answer: &nvp_io::Rgba8Image) {
        let Some(img) = self.doc.pixels(cut.layer) else {
            self.message = Some("The layer is gone, so the result was not used".into());
            return;
        };
        let (lw, lh) = (img.width(), img.height());
        let (x0, y0, x1, y1) = cut.rect;
        let (w, h) = (x1 - x0, y1 - y0);
        let alpha = alpha_resized(answer, w, h);
        let mut mask = nvp_core::LayerMask::hide_all(lw, lh);
        let t = nvp_core::TILE_SIZE;
        for y in 0..h {
            for x in 0..w {
                let v = alpha[(y * w + x) as usize];
                if v == 0 {
                    continue;
                }
                let (px, py) = (x0 + x, y0 + y);
                mask.tile_for_edit((px / t, py / t))[((py % t) * t + px % t) as usize] = v;
            }
        }
        self.exec(nvp_core::SetMask::new(
            "Remove background",
            cut.layer,
            Some(mask),
        ));
        self.edit_mask = false;
        self.message = Some("The background is hidden by a mask on the layer".into());
    }
}

/// The AI image window and its confirmation window.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    let busy = app.ai_poll();
    app.ai_poll_models();
    let finding = app.ai.models_job.is_some();
    if finding {
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }
    if busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }
    confirm_window(ctx, app);
    progress_window(ctx, app);
    description_window(ctx, app);
    if !app.ai.open {
        return;
    }
    let mut open = true;
    let mut generate = false;
    let mut cutout = false;
    let (mut find_models, mut pick_workflow) = (false, false);
    let (mut describe_layer, mut describe_page) = (false, false);
    let mut edit_kind: Option<EditKind> = None;
    let (mut save_key, mut remove_key) = (false, false);
    let all = providers();
    let infos: Vec<(String, String)> = all
        .iter()
        .map(|p| (p.info().id.to_string(), p.info().name.to_string()))
        .collect();
    let win_id = egui::Id::new("AI Image");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("AI Image"))
        .max_height((ctx.content_rect().height() - 60.0).max(300.0))
        .default_width(430.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "AI Image", None, true) {
                open = false;
            }
            egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
            ui.weak(
                "Make a picture from words, remove a background, or have a picture described. You see what is sent before anything leaves your computer.",
            );
            let mut settings = app.settings.clone();
            let current = settings.ai_provider.clone();
            egui::Grid::new("ai_grid").num_columns(2).show(ui, |ui| {
                ui.label("Service");
                egui::ComboBox::from_id_salt("ai_provider")
                    .selected_text(
                        infos
                            .iter()
                            .find(|(id, _)| *id == current)
                            .map_or("(unknown)", |(_, n)| n.as_str()),
                    )
                    .show_ui(ui, |ui| {
                        for (id, name) in &infos {
                            ui.selectable_value(&mut settings.ai_provider, id.clone(), name);
                        }
                    }).named("Service");
                ui.end_row();
                let (draws, looks) = provider(&current).map_or((false, false), |p| {
                    (
                        p.info().actions.contains(&Action::TextToImage),
                        p.info().actions.contains(&Action::DescribeImage),
                    )
                });
                if let Some(cfg) = app.ai_config(&current) {
                    let mut endpoint = cfg.endpoint.clone();
                    ui.label("Address");
                    ui.add_field(egui::TextEdit::singleline(&mut endpoint).desired_width(280.0)).named("Address");
                    ui.end_row();
                    if endpoint != cfg.endpoint {
                        settings.ai_endpoints.insert(current.clone(), endpoint);
                    }
                    if draws {
                        let mut model = cfg.model.clone();
                        ui.label("Model for pictures");
                        ui.add_field(egui::TextEdit::singleline(&mut model).desired_width(280.0)).named("Model for pictures");
                        ui.end_row();
                        if model != cfg.model {
                            settings.ai_models.insert(current.clone(), model);
                        }
                    }
                    if looks {
                        let mut v = cfg.vision_model.clone();
                        ui.label("Model for looking");
                        ui.add_field(egui::TextEdit::singleline(&mut v).desired_width(280.0)).named("Model for looking");
                        ui.end_row();
                        if v != cfg.vision_model {
                            settings.ai_vision_models.insert(current.clone(), v);
                        }
                    }
                }
                if draws {
                    ui.label("Size");
                    egui::ComboBox::from_id_salt("ai_size")
                        .selected_text(format!("{0} x {0} px", settings.ai_size))
                        .show_ui(ui, |ui| {
                            for s in AI_SIZES {
                                ui.selectable_value(
                                    &mut settings.ai_size,
                                    s,
                                    format!("{s} x {s} px"),
                                );
                            }
                        }).named("Size");
                    ui.end_row();
                }
            });
            if settings != app.settings {
                app.set_preferences(settings);
            }
            let this = app.settings.ai_provider.clone();
            // Services that can say which models they have.
            let can_list = app
                .ai_config(&this)
                .zip(provider(&this))
                .is_some_and(|(c, p)| p.models_request(&c, None).is_some());
            if can_list {
                ui.horizontal(|ui| {
                    find_models = ui
                        .add_enabled(!finding, egui::Button::new("Find models"))
                        .on_hover_text("Asks the server which models are installed")
                        .clicked();
                    if finding {
                        ui.spinner();
                    }
                });
                if let Some(list) = app.ai.models.get(&this).cloned() {
                    let draws = provider(&this)
                        .is_some_and(|p| p.info().actions.contains(&Action::TextToImage));
                    let looks = provider(&this)
                        .is_some_and(|p| p.info().actions.contains(&Action::DescribeImage));
                    egui::ComboBox::from_id_salt("ai_found")
                        .selected_text(
                            app.ai
                                .picked
                                .clone()
                                .filter(|p| list.contains(p))
                                .unwrap_or_else(|| "Installed models".into()),
                        )
                        .width(280.0)
                        .show_ui(ui, |ui| {
                            for name in &list {
                                if ui
                                    .selectable_label(app.ai.picked.as_ref() == Some(name), name)
                                    .clicked()
                                {
                                    app.ai.picked = Some(name.clone());
                                }
                            }
                        });
                    if let Some(name) = app.ai.picked.clone().filter(|p| list.contains(p)) {
                        ui.horizontal(|ui| {
                            let mut s = app.settings.clone();
                            if draws && ui.button("Use for pictures").clicked() {
                                s.ai_models.insert(this.clone(), name.clone());
                            }
                            if looks && ui.button("Use for looking").clicked() {
                                s.ai_vision_models.insert(this.clone(), name.clone());
                            }
                            if s != app.settings {
                                app.set_preferences(s);
                            }
                        });
                    }
                }
            }
            if this == "comfyui" {
                ui.horizontal(|ui| {
                    ui.label("Workflow");
                    let shown = app
                        .settings
                        .ai_workflows
                        .get(&this)
                        .map_or("the built-in one".to_string(), |p| p.display().to_string());
                    ui.add(egui::Label::new(shown).truncate());
                    if ui.small_button("Choose file...").clicked() {
                        pick_workflow = true;
                    }
                    if app.settings.ai_workflows.contains_key(&this) && ui.small_button("Use the built-in").clicked()
                    {
                        let mut s = app.settings.clone();
                        s.ai_workflows.remove(&this);
                        app.set_preferences(s);
                    }
                });
            }
            let id = app.settings.ai_provider.clone();
            let needs_key = provider(&id).is_some_and(|p| p.info().needs_key);
            if needs_key {
                let has_key = matches!(app.ai_services.keys.get(&id), Ok(Some(_)));
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(if has_key { "Key: saved" } else { "Key: none" });
                    ui.weak(format!("({})", app.ai_services.keys.describe()));
                    if has_key {
                        remove_key = ui.small_button("Remove key").clicked();
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_field(
                        egui::TextEdit::singleline(&mut app.ai.key_input)
                            .password(true)
                            .desired_width(280.0)
                            .hint_text("paste your API key"),
                    ).named("paste your API key");
                    save_key = ui
                        .add_enabled(!app.ai.key_input.trim().is_empty(), egui::Button::new("Save key"))
                        .clicked();
                });
            }
            let supports_pictures =
                provider(&id).is_some_and(|p| p.info().actions.contains(&Action::TextToImage));
            if supports_pictures {
                ui.separator();
                ui.add_field(
                    egui::TextEdit::multiline(&mut app.ai.prompt)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .char_limit(crate::aistore::MAX_PROMPT_CHARS)
                        .hint_text("what should the picture show?"),
                ).named("Picture prompt");
            }
            if supports_pictures {
            ui.horizontal(|ui| {
                let supports = supports_pictures;
                generate = ui
                    .add_enabled(
                        supports && !busy && !app.ai.prompt.trim().is_empty(),
                        egui::Button::new("Generate..."),
                    )
                    .clicked();
                ui.label("Variations");
                let mut n = app.ai.variation_count();
                if ui
                    .add_field(egui::DragValue::new(&mut n).range(1..=MAX_VARIATIONS))
                    .named("Variations")
                    .on_hover_text(
                        "How many pictures one Send asks for. Each one is a separate request \
                         that the service may bill separately.",
                    )
                    .changed()
                {
                    app.ai.variations = n;
                }
                if busy {
                    ui.spinner();
                    ui.label("Waiting for the picture...");
                }
            });
            }
            if supports_pictures {
                prompt_library(ui, app);
            }
            history_section(ui, app);
            if provider(&id).is_some_and(|p| p.info().actions.contains(&Action::RemoveBackground)) {
                ui.separator();
                let ok = app.can_cutout() && !busy;
                cutout = ui
                    .add_enabled(ok, egui::Button::new("Remove background of the selected layer..."))
                    .on_hover_text(
                        "Sends the layer's picture to the service; the answer hides the \
                         background with a mask on the layer",
                    )
                    .clicked();
                if let Err(why) = app.cutout_layer() {
                    ui.weak(why);
                }
            }
            let actions: &[Action] = provider(&id).map_or(&[], |p| p.info().actions);
            let edits = [
                (Action::EditImage, EditKind::Instruct, "Edit the selected layer with the text above..."),
                (Action::Inpaint, EditKind::Inpaint, "Fill the selected area with the text above..."),
                (Action::EraseObject, EditKind::Erase, "Erase what is selected..."),
                (Action::Upscale, EditKind::Upscale, "Make the selected layer bigger (upscale)..."),
                (Action::Outpaint, EditKind::Outpaint, "Extend the selected layer..."),
            ];
            if edits.iter().any(|(a, _, _)| actions.contains(a)) {
                ui.separator();
                ui.label("Change a picture");
                for (action, kind, label) in edits {
                    if !actions.contains(&action) {
                        continue;
                    }
                    if kind == EditKind::Outpaint {
                        ui.horizontal(|ui| {
                            for (i, name) in ["left", "right", "top", "bottom"].iter().enumerate() {
                                ui.label(*name);
                                ui.add_field(
                                    egui::DragValue::new(&mut app.ai.extend[i])
                                        .range(0..=crate::aiedit::MAX_EXTEND)
                                        .suffix(" px"),
                                );
                            }
                        });
                    }
                    let blocked = app.edit_blocked(kind);
                    let r = ui.add_enabled(blocked.is_ok() && !busy, egui::Button::new(label));
                    if let Err(why) = &blocked {
                        r.on_hover_text(why);
                    } else if r.clicked() {
                        edit_kind = Some(kind);
                    }
                }
                ui.weak("The result is a new layer; Undo takes it away.");
            }
            if provider(&id).is_some_and(|p| p.info().actions.contains(&Action::DescribeImage)) {
                ui.separator();
                ui.label("Describe a picture");
                ui.add_field(
                    egui::TextEdit::multiline(&mut app.ai.question)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .hint_text(DEFAULT_QUESTION),
                ).named("Describe a picture");
                ui.horizontal(|ui| {
                    describe_layer = ui
                        .add_enabled(
                            app.selected.is_some() && !busy,
                            egui::Button::new("Describe the selected layer..."),
                        )
                        .clicked();
                    describe_page = ui
                        .add_enabled(
                            app.has_document && !busy,
                            egui::Button::new("Describe the whole picture..."),
                        )
                        .clicked();
                });
                if !supports_pictures && busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Waiting for the answer...");
                    });
                }
            }
        });
        });
    if save_key {
        let id = app.settings.ai_provider.clone();
        let key = std::mem::take(&mut app.ai.key_input);
        app.message = Some(match app.ai_services.keys.set(&id, &key) {
            Ok(()) => "Key saved".into(),
            Err(e) => format!("The key could not be saved: {e}"),
        });
    }
    if remove_key {
        let id = app.settings.ai_provider.clone();
        app.message = Some(match app.ai_services.keys.delete(&id) {
            Ok(()) => "Key removed".into(),
            Err(e) => format!("The key could not be removed: {e}"),
        });
    }
    if generate {
        let id = app.settings.ai_provider.clone();
        if let Some(mut config) = app.ai_config(&id) {
            if let Some(path) = app.settings.ai_workflows.get(&id).cloned() {
                match read_workflow(&path) {
                    Ok(text) => config.workflow = Some(text),
                    Err(e) => {
                        app.message = Some(format!("The workflow file could not be read: {e}"));
                        app.ai.open = open;
                        return;
                    }
                }
            }
            let side = app.settings.ai_size;
            app.ai.confirm = Some(Confirm {
                host: host_of(&config.endpoint),
                provider_id: id,
                config,
                request: AiRequest::TextToImage {
                    prompt: app.ai.prompt.trim().to_string(),
                    width: side,
                    height: side,
                },
                kind: JobKind::Picture,
                preview: None,
                subject: String::new(),
                count: app.ai.variation_count(),
            });
        }
    }
    if find_models {
        app.ai_find_models();
    }
    if pick_workflow {
        app.ask_for_path(crate::app::FileAction::AiWorkflow);
    }
    if cutout {
        app.ai.confirm = app.prepare_cutout();
    }
    if let Some(kind) = edit_kind {
        app.ai.confirm = app.prepare_edit(kind);
    }
    if describe_layer {
        app.ai.confirm = app.prepare_describe_layer();
    }
    if describe_page {
        app.ai.confirm = app.prepare_describe_page();
    }
    app.ai.open = open;
}

/// The words a service wrote about a picture.
fn description_window(ctx: &egui::Context, app: &mut Ui) {
    let Some(text) = app.ai.described.clone() else {
        return;
    };
    let mut open = true;
    let mut copy = false;
    let win_id = egui::Id::new("Description");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Description"))
        .default_width(420.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Description", None, true) {
                open = false;
            }
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(&text).selectable(true));
                });
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    copy = ui
                        .add(crate::dialogshell::secondary_button("Copy"))
                        .clicked();
                },
            );
        });
    if copy {
        ctx.copy_text(text);
        app.message = Some("The description is copied".into());
    }
    if !open {
        app.ai.described = None;
    }
}

/// The "to whom" lines of the confirmation window: the service and its address, the model that
/// really gets the request (the looking model for a description), and for a plugin service every
/// server the user allowed it to reach (the plugin picks the address itself).
fn confirm_lines(
    name: &str,
    host: &str,
    provider_id: &str,
    request: &AiRequest,
    config: &ProviderConfig,
    plugin_hosts: Option<Vec<String>>,
) -> Vec<String> {
    let mut out = vec![format!("To: {name} ({host})")];
    let model = match request {
        AiRequest::DescribeImage { .. } => &config.vision_model,
        _ => &config.model,
    };
    out.push(format!("Model: {model}"));
    if let Some(hosts) = plugin_hosts.filter(|_| provider_id.starts_with("plugin.")) {
        if hosts.is_empty() {
            out.push("This plugin may not reach any server yet.".into());
        } else {
            out.push(format!(
                "The plugin may send it to: {} (and their sub-domains)",
                hosts.join(", ")
            ));
        }
    }
    out
}

/// Shows exactly what will be sent and to whom; Send is the only way it goes.
fn confirm_window(ctx: &egui::Context, app: &mut Ui) {
    // The preview picture becomes a texture the first time it is shown.
    if let Some(c) = app.ai.confirm.as_mut()
        && let Some((image, texture)) = c.preview.as_mut()
        && texture.is_none()
    {
        *texture =
            Some(ctx.load_texture("ai-preview", image.clone(), egui::TextureOptions::LINEAR));
    }
    let layer_name = match app.ai.confirm.as_ref().map(|c| &c.kind) {
        Some(JobKind::RemoveBackground(cut)) => app.doc.layer(cut.layer).map(|l| l.name.clone()),
        _ => None,
    };
    let Some(c) = &app.ai.confirm else { return };
    let (mut send, mut cancel) = (false, false);
    crate::dialogshell::window(ctx, "Send to an AI service?", "Send to an AI service?")
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Send to an AI service?", None, true) {
                cancel = true;
            }
            let name = provider(&c.provider_id).map_or("the service", |p| p.info().name);
            for line in confirm_lines(
                name,
                &c.host,
                &c.provider_id,
                &c.request,
                &c.config,
                crate::aiplugin::allowed_hosts_of(&c.provider_id),
            ) {
                ui.label(line);
            }
            ui.label(requests_line(c.count));
            if let AiRequest::DescribeImage { png, question } = &c.request {
                ui.label(format!(
                    "This picture of {} will be sent ({} KB):",
                    match &c.kind {
                        JobKind::Describe { what } => what.as_str(),
                        _ => "the picture",
                    },
                    png.len().div_ceil(1024)
                ));
                if let Some((_, Some(tex))) = &c.preview {
                    ui.add(egui::Image::new(tex).max_size(egui::vec2(220.0, 160.0)));
                }
                ui.label("together with this question:");
                let mut shown = question.clone();
                ui.add_field(
                    egui::TextEdit::multiline(&mut shown)
                        .desired_rows(2)
                        .desired_width(380.0)
                        .interactive(false),
                ).named("Extra instruction");
            }
            if let AiRequest::Edit(e) = &c.request {
                ui.label(format!(
                    "This picture of {} will be sent ({} KB){}:",
                    c.subject,
                    e.png.len().div_ceil(1024),
                    if e.mask.is_some() {
                        ", with a mask of the area you selected"
                    } else {
                        ""
                    }
                ));
                if let Some((_, Some(tex))) = &c.preview {
                    ui.add(egui::Image::new(tex).max_size(egui::vec2(220.0, 160.0)));
                }
                ui.label(format!("What it will do: {}", e.kind.action().label()));
                if e.kind == nvp_ai::EditKind::Outpaint {
                    ui.label(format!(
                        "Extend by (left, right, top, bottom): {} / {} / {} / {} px",
                        e.extend[0], e.extend[1], e.extend[2], e.extend[3]
                    ));
                }
                if !e.prompt.is_empty() {
                    ui.label("together with this text:");
                    let mut shown = e.prompt.clone();
                    ui.add_field(
                        egui::TextEdit::multiline(&mut shown)
                            .desired_rows(2)
                            .desired_width(380.0)
                            .interactive(false),
                    ).named("Extra instruction");
                }
            }
            if let AiRequest::RemoveBackground { png } = &c.request {
                ui.label(format!(
                    "This picture of the layer \"{}\" will be sent ({} KB):",
                    layer_name.clone().unwrap_or_default(),
                    png.len().div_ceil(1024)
                ));
                if let Some((_, Some(tex))) = &c.preview {
                    ui.add(egui::Image::new(tex).max_size(egui::vec2(220.0, 160.0)));
                }
            }
            if let AiRequest::TextToImage {
                prompt,
                width,
                height,
            } = &c.request
            {
                ui.label(format!("Picture size: {width} x {height} px"));
                ui.label("This text will be sent:");
                let mut shown = prompt.clone();
                ui.add_field(
                    egui::TextEdit::multiline(&mut shown)
                        .desired_rows(3)
                        .desired_width(380.0)
                        .interactive(false),
                ).named("Text to send");
            }
            ui.weak(match c.kind {
                JobKind::Picture => {
                    "Nothing from your document is sent. Your key is sent to the service as its login."
                }
                JobKind::RemoveBackground(_) | JobKind::Describe { .. } | JobKind::Edit(_) => {
                    "Only this picture is sent, nothing else from your document. Your key is sent to the service as its login."
                }
            });
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    send = ui.add(crate::dialogshell::primary_button("Send")).clicked();
                    cancel |= ui
                        .add(crate::dialogshell::secondary_button("Cancel"))
                        .clicked();
                },
            );
        });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        cancel = true;
    }
    if send {
        if let Some(c) = app.ai.confirm.take() {
            app.ai_send(c);
        }
    } else if cancel {
        app.ai.confirm = None;
    }
}

/// The card shown while a request runs: what it is, for whom, how long, and Cancel.
pub fn progress_window(ctx: &egui::Context, app: &mut Ui) {
    let Some(job) = &app.ai.job else {
        return;
    };
    let elapsed = job.started.elapsed().as_secs();
    let answered = job.runs.iter().filter(|r| r.result.is_some()).count();
    let total = job.runs.len();
    let lines = [
        format!("To: {} ({})", job.service, job.host),
        format!("Model: {}", job.model),
        format!("What: {}", job.action),
        format!(
            "Waiting: {}:{:02}{}",
            elapsed / 60,
            elapsed % 60,
            if total > 1 {
                format!(", {answered} of {total} answers in")
            } else {
                String::new()
            }
        ),
    ];
    let sent = job.prompt.trim().chars().take(160).collect::<String>();
    let mut cancel = false;
    crate::dialogshell::window_beside(ctx, "Waiting for an AI service", "ai_progress")
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -48.0])
        .show(ctx, |ui| {
            ui.set_width(380.0);
            if crate::dialogshell::title_row(ui, "Waiting for an AI service", None, false) {
                cancel = true;
            }
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("The request is on its way.");
            });
            for l in &lines {
                ui.label(l);
            }
            if !sent.is_empty() {
                ui.add(
                    egui::Label::new(egui::RichText::new(format!("Text: {sent}")).weak()).wrap(),
                );
            }
            let (_, stop) = crate::dialogshell::footer(
                ui,
                |_| (),
                |ui| {
                    ui.add(crate::dialogshell::secondary_button("Cancel"))
                        .on_hover_text(
                            "Stops waiting. Nothing that arrives later is used; the service may \
                             still finish and bill a request it already has.",
                        )
                        .clicked()
                },
            );
            cancel |= stop;
        });
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
    if cancel {
        app.ai_cancel();
    }
}

/// How long ago, in words.
fn ago(then: u64, now: u64) -> String {
    let d = now.saturating_sub(then);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => format!("{} h ago", d / 3600),
        _ => format!("{} days ago", d / 86_400),
    }
}

/// The saved prompts: pick one, put it in the box, rename, delete; save the box under a name.
fn prompt_library(ui: &mut egui::Ui, app: &mut Ui) {
    let saved = app.ai.store.prompts();
    egui::CollapsingHeader::new(format!("Prompt library ({})", saved.len()))
        .id_salt("ai_prompt_library")
        .show(ui, |ui| {
            let picked = app
                .ai
                .prompt_pick
                .clone()
                .filter(|n| saved.iter().any(|p| p.name.eq_ignore_ascii_case(n)));
            egui::ComboBox::from_id_salt("ai_prompt_pick")
                .selected_text(picked.clone().unwrap_or_else(|| "Saved prompts".into()))
                .width(280.0)
                .show_ui(ui, |ui| {
                    for p in &saved {
                        if ui
                            .selectable_label(picked.as_deref() == Some(p.name.as_str()), &p.name)
                            .clicked()
                        {
                            app.ai.prompt_pick = Some(p.name.clone());
                            app.ai.prompt_name = p.name.clone();
                        }
                    }
                })
                .response
                .named("Saved prompts");
            if let Some(name) = picked {
                if let Some(p) = saved.iter().find(|p| p.name.eq_ignore_ascii_case(&name)) {
                    ui.add(egui::Label::new(egui::RichText::new(p.text.clone()).weak()).truncate());
                }
                ui.horizontal(|ui| {
                    if ui.button("Insert in the prompt").clicked() {
                        app.ai_insert_prompt(&name);
                    }
                    if ui.button("Delete prompt").clicked() {
                        app.ai.store.delete_prompt(&name);
                        app.ai.prompt_pick = None;
                        app.message = Some(format!("Deleted the prompt \"{name}\""));
                    }
                });
                if ui
                    .button("Rename to the name below")
                    .on_hover_text("Uses the name typed in the field below")
                    .clicked()
                {
                    let to = app.ai.prompt_name.clone();
                    match app.ai.store.rename_prompt(&name, &to) {
                        Ok(()) => app.ai.prompt_pick = Some(to.trim().to_string()),
                        Err(e) => app.message = Some(e),
                    }
                }
            }
            ui.horizontal(|ui| {
                ui.add_field(
                    egui::TextEdit::singleline(&mut app.ai.prompt_name)
                        .char_limit(crate::aistore::MAX_NAME_CHARS)
                        .desired_width(200.0)
                        .hint_text("name"),
                )
                .named("Prompt name");
                if ui
                    .button("Save the prompt above")
                    .on_hover_text("Saves the text in the prompt box under this name")
                    .clicked()
                {
                    let (name, text) = (app.ai.prompt_name.clone(), app.ai.prompt.clone());
                    match app.ai.store.save_prompt(&name, &text) {
                        Ok(()) => {
                            app.ai.prompt_pick = Some(name.trim().to_string());
                            app.message = Some("Prompt saved".into());
                        }
                        Err(e) => app.message = Some(e),
                    }
                }
            });
        });
}

/// The requests of earlier runs: reuse the text, place a kept result again, delete.
fn history_section(ui: &mut egui::Ui, app: &mut Ui) {
    let list = app.ai.store.history();
    egui::CollapsingHeader::new(format!("History ({})", list.len()))
        .id_salt("ai_history")
        .show(ui, |ui| {
            if list.is_empty() {
                ui.weak("Nothing yet. Every request you send is listed here.");
                return;
            }
            let (mut reuse, mut again, mut delete, mut clear) = (None, None, None, false);
            let now = crate::aistore::now();
            if app.ai.thumbs.len() > 200 {
                app.ai.thumbs.clear();
            }
            for e in &list {
                ui.horizontal(|ui| {
                    if let Some(t) = &e.thumb {
                        let tex = app.ai.thumbs.entry(e.id).or_insert_with(|| {
                            ui.ctx().load_texture(
                                format!("ai-history-{}", e.id),
                                egui::ColorImage::from_rgba_unmultiplied(
                                    [t.width as usize, t.height as usize],
                                    &t.rgba,
                                ),
                                egui::TextureOptions::LINEAR,
                            )
                        });
                        ui.add(egui::Image::new(&*tex).max_size(egui::vec2(48.0, 48.0)));
                    }
                    ui.vertical(|ui| {
                        let service =
                            provider(&e.provider).map_or(e.provider.as_str(), |p| p.info().name);
                        let status = match &e.status {
                            crate::aistore::Status::Failed(m) => format!("failed: {m}"),
                            s => s.word().to_string(),
                        };
                        ui.add(
                            egui::Label::new(format!(
                                "{} - {service} ({}) - {status} - {}",
                                e.action,
                                e.model,
                                ago(e.time, now)
                            ))
                            .truncate(),
                        );
                        if !e.prompt.is_empty() {
                            ui.add(
                                egui::Label::new(egui::RichText::new(e.prompt.clone()).weak())
                                    .truncate(),
                            );
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !e.prompt.is_empty(),
                                    egui::Button::new("Reuse prompt"),
                                )
                                .clicked()
                            {
                                reuse = Some(e.prompt.clone());
                            }
                            let kept = app.ai.kept.iter().any(|(id, _)| *id == e.id);
                            let r = ui.add_enabled(
                                kept && app.has_document,
                                egui::Button::new("Place again"),
                            );
                            if !kept {
                                r.clone().on_disabled_hover_text(
                                    "Only results from this session are kept in memory",
                                );
                            }
                            if r.clicked() {
                                again = Some(e.id);
                            }
                            if ui.button("Delete").clicked() {
                                delete = Some(e.id);
                            }
                        });
                    });
                });
                ui.separator();
            }
            if ui.button("Clear history").clicked() {
                clear = true;
            }
            if let Some(t) = reuse {
                app.ai.prompt = t.chars().take(crate::aistore::MAX_PROMPT_CHARS).collect();
            }
            if let Some(id) = again
                && let Err(e) = app.ai_place_again(id)
            {
                app.message = Some(e);
            }
            if let Some(id) = delete {
                app.ai.store.delete_entry(id);
                app.ai.kept.retain(|(k, _)| *k != id);
                app.ai.thumbs.remove(&id);
            }
            if clear {
                app.ai.store.clear_history();
                app.ai.kept.clear();
                app.ai.thumbs.clear();
            }
        });
}

impl Ui {
    /// Puts a saved prompt in the prompt box (after the text there, on a new line).
    pub(crate) fn ai_insert_prompt(&mut self, name: &str) -> bool {
        let Some(p) = self.ai.store.prompt(name) else {
            return false;
        };
        let mut text = self.ai.prompt.trim_end().to_string();
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&p.text);
        self.ai.prompt = text
            .chars()
            .take(crate::aistore::MAX_PROMPT_CHARS)
            .collect();
        true
    }
}

/// How many requests Send makes, with a reminder that each one may cost money.
fn requests_line(count: u32) -> String {
    if count > 1 {
        format!(
            "Requests: {count}. Each makes its own picture and the service may bill each one \
             separately (about {count} times the price of one)."
        )
    } else {
        "Requests: 1. The service may bill it to your account.".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window names the model that really gets the request and every server a plugin may
    /// reach, not only the address the request starts at.
    #[test]
    fn the_confirmation_names_the_looking_model_and_the_plugins_servers() {
        let config = ProviderConfig {
            endpoint: "https://api.example.com".into(),
            model: "painter-1".into(),
            vision_model: "looker-2".into(),
            workflow: None,
        };
        let describe = AiRequest::DescribeImage {
            png: vec![1, 2, 3],
            question: "what?".into(),
        };
        let draw = AiRequest::TextToImage {
            prompt: "a cat".into(),
            width: 512,
            height: 512,
        };
        let lines = confirm_lines("Svc", "api.example.com", "openai", &describe, &config, None);
        assert!(lines.iter().any(|l| l == "Model: looker-2"), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("painter-1")), "{lines:?}");
        let lines = confirm_lines("Svc", "api.example.com", "openai", &draw, &config, None);
        assert!(lines.iter().any(|l| l == "Model: painter-1"), "{lines:?}");
        let hosts = Some(vec![
            "example.com".to_string(),
            "cdn.example.net".to_string(),
        ]);
        let lines = confirm_lines(
            "Svc",
            "api.example.com",
            "plugin.p.svc",
            &draw,
            &config,
            hosts,
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("example.com, cdn.example.net")),
            "{lines:?}"
        );
        let lines = confirm_lines("Svc", "x", "plugin.p.svc", &draw, &config, Some(vec![]));
        assert!(lines.iter().any(|l| l.contains("may not reach any server")));
    }

    /// Never touches the network: every test runs without one.
    struct NoNetwork;

    impl Transport for NoNetwork {
        fn send(&self, _: &nvp_ai::HttpRequest) -> Result<nvp_ai::HttpResponse, AiError> {
            Err(AiError::Network(
                "this test cannot reach the network".into(),
            ))
        }
    }

    /// Answers a remove-background request with a picture that is opaque in a disc only.
    struct Cutter;

    impl Transport for Cutter {
        fn send(&self, r: &nvp_ai::HttpRequest) -> Result<nvp_ai::HttpResponse, AiError> {
            assert!(r.url.ends_with("/edit/remove-background"), "{}", r.url);
            let (w, h) = (50u32, 50u32);
            let mut data = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let d = ((x as f32 - 25.0).powi(2) + (y as f32 - 25.0).powi(2)).sqrt();
                    let a = if d < 15.0 { 255 } else { 0 };
                    data[((y * w + x) * 4) as usize..][..4].copy_from_slice(&[10, 200, 30, a]);
                }
            }
            let png = nvp_io::encode_png(&nvp_io::Rgba8Image {
                width: w,
                height: h,
                data,
                source_profile: None,
            })
            .unwrap();
            Ok(nvp_ai::HttpResponse {
                status: 200,
                body: png,
            })
        }
    }

    #[test]
    fn removing_a_background_masks_the_layer_with_the_answers_transparency() {
        let mut ui = Ui::demo();
        ui.ai_services = Services {
            keys: Arc::new(nvp_ai::MemoryKeys::default()),
            net: Arc::new(Cutter),
        };
        ui.settings.ai_provider = "stability".into();
        ui.ai_services.keys.set("stability", "k").unwrap();
        let id = ui
            .doc
            .add_layer(None, "Photo", nvp_core::LayerKind::Pixel)
            .unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(100, 100, 200, 200, [200, 20, 20, 255]);
        ui.select_only(id);
        assert!(ui.can_cutout());
        let confirm = ui.prepare_cutout().expect("a confirmation");
        // What is sent is the layer's content box, not the whole canvas, and nothing is sent yet.
        match &confirm.request {
            AiRequest::RemoveBackground { png } => {
                let sent = nvp_io::decode_image_bytes(png, 1_000_000).unwrap();
                assert_eq!((sent.width, sent.height), (200, 200));
            }
            other => panic!("{other:?}"),
        }
        assert!(confirm.preview.is_some() && ui.ai.job.is_none());
        ui.ai_send(confirm);
        for _ in 0..400 {
            if !ui.ai_poll() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mask = ui.doc.mask(id).expect("a mask was made");
        // Inside the disc (the middle of the 200 px square) the layer shows, in its corner not.
        assert_eq!(mask.value(200, 200), 255);
        assert_eq!(mask.value(105, 105), 0);
        assert_eq!(mask.value(10, 10), 0);
        // One undo step takes the mask away again.
        ui.undo();
        assert!(ui.doc.mask(id).is_none());
        // A layer with a mask, a text layer and a too small picture are refused.
        ui.redo();
        assert!(!ui.can_cutout());
        let small = ui
            .doc
            .add_layer(None, "Small", nvp_core::LayerKind::Pixel)
            .unwrap();
        ui.doc
            .pixels_mut(small)
            .unwrap()
            .fill_rect(0, 0, 20, 20, [1, 2, 3, 255]);
        ui.select_only(small);
        assert!(ui.prepare_cutout().is_none());
        assert!(ui.message.clone().unwrap_or_default().contains("too small"));
    }

    /// Answers a "describe" request like Anthropic's service would.
    struct Describer;

    impl Transport for Describer {
        fn send(&self, r: &nvp_ai::HttpRequest) -> Result<nvp_ai::HttpResponse, AiError> {
            assert!(r.url.ends_with("/messages"), "{}", r.url);
            assert!(r.headers.iter().any(|(k, _)| k == "x-api-key"));
            Ok(nvp_ai::HttpResponse {
                status: 200,
                body: br#"{"content":[{"type":"text","text":"A drawing of a wave."}]}"#.to_vec(),
            })
        }
    }

    #[test]
    fn describing_the_picture_or_a_layer_shows_what_is_sent_and_then_the_words() {
        let mut ui = Ui::demo();
        ui.ai_services = Services {
            keys: Arc::new(nvp_ai::MemoryKeys::default()),
            net: Arc::new(Describer),
        };
        ui.settings.ai_provider = "anthropic".into();
        ui.ai_services.keys.set("anthropic", "k").unwrap();
        let revision = ui.doc.revision();
        let confirm = ui.prepare_describe_page().expect("a confirmation");
        // The question is the default one until the user writes another, and the picture is a PNG.
        match &confirm.request {
            AiRequest::DescribeImage { png, question } => {
                assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
                assert_eq!(question, DEFAULT_QUESTION);
            }
            other => panic!("{other:?}"),
        }
        assert!(confirm.preview.is_some());
        assert!(ui.ai.job.is_none(), "nothing is sent before Send");
        assert_eq!(ui.doc.revision(), revision, "the document is not touched");
        ui.ai_send(confirm);
        for _ in 0..400 {
            if !ui.ai_poll() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(ui.ai.described.as_deref(), Some("A drawing of a wave."));
        // A layer: its own bounds, on white.
        ui.ai.question = "What colour is it?".into();
        let ink = ui
            .doc
            .walk()
            .into_iter()
            .find(|&i| ui.doc.layer(i).is_some_and(|l| l.name == "Ink"))
            .unwrap();
        ui.select_only(ink);
        let confirm = ui.prepare_describe_layer().expect("a confirmation");
        match &confirm.request {
            AiRequest::DescribeImage { png, question } => {
                let sent = nvp_io::decode_image_bytes(png, 100_000_000).unwrap();
                let (cw, ch) = ui.doc.canvas_size();
                assert!(sent.width < cw && sent.height < ch, "only the layer's box");
                assert_eq!(question, "What colour is it?");
                // Flattened on white: no transparent pixel is sent.
                assert!(sent.data.chunks(4).all(|p| p[3] == 255));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            confirm.kind,
            JobKind::Describe {
                what: "the layer \"Ink\"".into()
            }
        );
    }

    /// A ComfyUI on this computer that has one checkpoint and finishes every job at once.
    struct FakeComfy;

    impl Transport for FakeComfy {
        fn send(&self, r: &nvp_ai::HttpRequest) -> Result<nvp_ai::HttpResponse, AiError> {
            let json = |text: &str| {
                Ok(nvp_ai::HttpResponse {
                    status: 200,
                    body: text.as_bytes().to_vec(),
                })
            };
            if r.url.ends_with("/object_info/CheckpointLoaderSimple") {
                return json(
                    r#"{"CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [["fox.safetensors"], {}]}}}}"#,
                );
            }
            if r.url.ends_with("/prompt") {
                return json(r#"{"prompt_id": "job1"}"#);
            }
            if r.url.ends_with("/history/job1") {
                return json(
                    r#"{"job1": {"outputs": {"9": {"images": [{"filename": "a.png", "subfolder": "", "type": "output"}]}}}}"#,
                );
            }
            if r.url.contains("/view?") {
                let img = nvp_io::encode_png(&nvp_io::Rgba8Image {
                    width: 16,
                    height: 16,
                    data: vec![200; 16 * 16 * 4],
                    source_profile: None,
                })
                .unwrap();
                return Ok(nvp_ai::HttpResponse {
                    status: 200,
                    body: img,
                });
            }
            Err(AiError::Network(format!("unexpected {}", r.url)))
        }
    }

    fn wait(ui: &mut Ui) {
        for _ in 0..400 {
            ui.ai_poll_models();
            if !ui.ai_poll() && ui.ai.models_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_local_comfyui_lists_its_models_and_makes_a_layer_without_a_key() {
        let mut ui = Ui::demo();
        ui.ai_services = Services {
            keys: Arc::new(nvp_ai::MemoryKeys::default()),
            net: Arc::new(FakeComfy),
        };
        ui.settings.ai_provider = "comfyui".into();
        ui.ai_find_models();
        wait(&mut ui);
        assert_eq!(ui.ai.models["comfyui"], ["fox.safetensors"]);
        ui.settings
            .ai_models
            .insert("comfyui".into(), "fox.safetensors".into());
        let layers = ui.doc.walk().len();
        let confirm = Confirm {
            provider_id: "comfyui".into(),
            config: ui.ai_config("comfyui").unwrap(),
            request: AiRequest::TextToImage {
                prompt: "a fox".into(),
                width: 512,
                height: 512,
            },
            host: "127.0.0.1:8188".into(),
            kind: JobKind::Picture,
            preview: None,
            subject: String::new(),
            count: 1,
        };
        ui.ai_send(confirm);
        wait(&mut ui);
        assert_eq!(ui.doc.walk().len(), layers + 1, "{:?}", ui.message);
        // A workflow file that is not in the API format is refused with a reason.
        let dir = std::env::temp_dir().join(format!("nvp-wf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.json");
        std::fs::write(&bad, r#"{"nodes": []}"#).unwrap();
        assert!(ui.choose_ai_workflow(&bad).is_err());
        let good = dir.join("good.json");
        std::fs::write(
            &good,
            r#"{"1": {"class_type": "KSampler", "inputs": {"seed": "%SEED%"}}}"#,
        )
        .unwrap();
        assert!(ui.choose_ai_workflow(&good).is_ok());
        assert_eq!(ui.settings.ai_workflows["comfyui"], good);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_host_is_picked_out_of_an_address() {
        assert_eq!(host_of("https://api.openai.com/v1"), "api.openai.com");
        assert_eq!(host_of("http://localhost:1234/v1/"), "localhost:1234");
        assert_eq!(host_of("example.org"), "example.org");
    }

    #[test]
    fn settings_override_the_defaults_and_nothing_is_sent_without_send() {
        let mut ui = Ui::demo();
        // Neither the real network nor the user's real keyring.
        ui.ai_services = Services {
            keys: Arc::new(nvp_ai::MemoryKeys::default()),
            net: Arc::new(NoNetwork),
        };
        let d = ui.ai_config("openai").unwrap();
        assert_eq!(d.model, "gpt-image-1");
        ui.settings
            .ai_models
            .insert("openai".into(), "other".into());
        assert_eq!(ui.ai_config("openai").unwrap().model, "other");
        assert!(ui.ai_config("nope").is_none());
        // Without a network sender the answer is a clear message, not a crash.
        ui.ai_services.keys.set("openai", "k").unwrap();
        let c = Confirm {
            provider_id: "openai".into(),
            config: ui.ai_config("openai").unwrap(),
            request: AiRequest::TextToImage {
                prompt: "fox".into(),
                width: 512,
                height: 512,
            },
            host: "h".into(),
            kind: JobKind::Picture,
            preview: None,
            subject: String::new(),
            count: 1,
        };
        ui.ai_send(c);
        for _ in 0..200 {
            if !ui.ai_poll() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let m = ui.message.clone().unwrap_or_default();
        assert!(m.contains("cannot reach the network"), "{m}");
    }

    /// Answers every picture request with the same small picture, after the gate opens.
    struct Painter {
        gate: Arc<std::sync::atomic::AtomicBool>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        fail_after: Option<usize>,
    }

    impl Transport for Painter {
        fn send(&self, r: &nvp_ai::HttpRequest) -> Result<nvp_ai::HttpResponse, AiError> {
            use std::sync::atomic::Ordering::SeqCst;
            let n = self.calls.fetch_add(1, SeqCst);
            while !self.gate.load(SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert!(r.url.ends_with("/images/generations"), "{}", r.url);
            if self.fail_after.is_some_and(|f| n >= f) {
                return Err(AiError::Network("no route".into()));
            }
            let png = nvp_io::encode_png(&nvp_io::Rgba8Image {
                width: 300,
                height: 200,
                data: vec![180; 300 * 200 * 4],
                source_profile: None,
            })
            .unwrap();
            let body = serde_json::json!({"data": [{"b64_json": nvp_core::base64::encode(&png)}]});
            Ok(nvp_ai::HttpResponse {
                status: 200,
                body: body.to_string().into_bytes(),
            })
        }
    }

    fn painter_ui(
        open: bool,
        fail_after: Option<usize>,
    ) -> (
        Ui,
        Arc<std::sync::atomic::AtomicBool>,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let gate = Arc::new(std::sync::atomic::AtomicBool::new(open));
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut ui = Ui::demo();
        ui.ai_services = Services {
            keys: Arc::new(nvp_ai::MemoryKeys::default()),
            net: Arc::new(Painter {
                gate: Arc::clone(&gate),
                calls: Arc::clone(&calls),
                fail_after,
            }),
        };
        ui.settings.ai_provider = "openai".into();
        ui.ai_services.keys.set("openai", "k").unwrap();
        (ui, gate, calls)
    }

    fn picture_confirm(ui: &Ui, prompt: &str, count: u32) -> Confirm {
        Confirm {
            provider_id: "openai".into(),
            config: ui.ai_config("openai").unwrap(),
            request: AiRequest::TextToImage {
                prompt: prompt.into(),
                width: 512,
                height: 512,
            },
            host: "api.openai.com".into(),
            kind: JobKind::Picture,
            preview: None,
            subject: String::new(),
            count,
        }
    }

    #[test]
    fn three_variations_are_three_layers_in_one_undo_step_and_three_history_entries() {
        let (mut ui, _gate, calls) = painter_ui(true, None);
        let layers = ui.doc.walk().len();
        let steps = ui.history.len();
        let c = picture_confirm(&ui, "a red fox", 3);
        assert!(requests_line(c.count).contains("Requests: 3"));
        assert!(requests_line(1).contains("Requests: 1"));
        ui.ai_send(c);
        wait(&mut ui);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert_eq!(ui.doc.walk().len(), layers + 3, "{:?}", ui.message);
        assert_eq!(ui.history.len(), steps + 1, "one undo step for all three");
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers, "one undo takes all three away");
        let h = ui.ai.store.history();
        assert_eq!(h.len(), 3);
        assert!(h.iter().all(|e| e.status == crate::aistore::Status::Done));
        assert!(
            h.iter()
                .all(|e| e.prompt == "a red fox" && e.model == "gpt-image-1")
        );
        let t = h[0].thumb.as_ref().expect("a thumbnail");
        assert!(t.width <= 128 && t.height <= 128);
        // The results are kept for this session: Place again makes one more layer.
        ui.ai_place_again(h[1].id).unwrap();
        assert_eq!(ui.doc.walk().len(), layers + 1);
        assert!(ui.ai_place_again(9999).is_err());
    }

    #[test]
    fn a_count_above_four_is_cut_and_other_kinds_send_one_request() {
        let (mut ui, _gate, calls) = painter_ui(true, None);
        let c = picture_confirm(&ui, "fox", 99);
        ui.ai_send(c);
        wait(&mut ui);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 4);
        ui.ai.variations = 0;
        assert_eq!(ui.ai.variation_count(), 1);
        ui.ai.variations = 77;
        assert_eq!(ui.ai.variation_count(), 4);
    }

    #[test]
    fn cancel_stops_waiting_and_a_late_answer_is_never_applied() {
        let (mut ui, gate, calls) = painter_ui(false, None);
        let layers = ui.doc.walk().len();
        let c = picture_confirm(&ui, "fox", 2);
        ui.ai_send(c);
        assert_eq!(ui.ai.api_state().0, "working");
        assert!(ui.ai_poll(), "still waiting");
        ui.ai_cancel();
        assert_eq!(ui.ai.api_state().0, "idle");
        // Let the workers finish after the cancel: their answers go nowhere.
        gate.store(true, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(!ui.ai_poll());
        assert_eq!(ui.doc.walk().len(), layers, "nothing applied");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        let h = ui.ai.store.history();
        assert_eq!(h.len(), 2);
        assert!(
            h.iter()
                .all(|e| e.status == crate::aistore::Status::Cancelled)
        );
        assert!(ui.message.clone().unwrap().contains("Stopped waiting"));
        // Cancel with nothing running does nothing.
        ui.ai_cancel();
        assert_eq!(ui.ai.store.history().len(), 2);
    }

    #[test]
    fn some_failures_are_reported_and_the_rest_still_arrive() {
        let (mut ui, _gate, _calls) = painter_ui(true, Some(2));
        let layers = ui.doc.walk().len();
        let c = picture_confirm(&ui, "fox", 4);
        ui.ai_send(c);
        wait(&mut ui);
        // Which two fail depends on thread timing, so only the counts are checked.
        assert_eq!(ui.doc.walk().len(), layers + 2);
        let h = ui.ai.store.history();
        let failed = h
            .iter()
            .filter(|e| matches!(e.status, crate::aistore::Status::Failed(_)))
            .count();
        assert_eq!(failed, 2);
        assert!(
            ui.message.clone().unwrap().contains("2 of 4"),
            "{:?}",
            ui.message
        );
    }

    #[test]
    fn cancel_prompts_insert_and_ages_read_right() {
        let (mut ui, gate, _calls) = painter_ui(false, None);
        let c = picture_confirm(&ui, "a red fox", 1);
        ui.ai_send(c);
        assert!(ui.ai.job.is_some());
        ui.ai_cancel();
        gate.store(true, std::sync::atomic::Ordering::SeqCst);
        // Saved prompts: insert appends on a new line and stays within the limit.
        ui.ai.prompt = "first".into();
        ui.ai.store.save_prompt("Fox", "a red fox").unwrap();
        assert!(ui.ai_insert_prompt("fox"));
        assert_eq!(ui.ai.prompt, "first\na red fox");
        assert!(!ui.ai_insert_prompt("missing"));
        assert_eq!(ago(100, 100), "just now");
        assert_eq!(ago(0, 125), "2 min ago");
        assert_eq!(ago(0, 7300), "2 h ago");
        assert_eq!(ago(0, 200_000), "2 days ago");
    }
}
