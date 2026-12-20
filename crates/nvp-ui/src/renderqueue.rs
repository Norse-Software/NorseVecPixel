//! The render queue: video and picture-sequence exports of the timeline, one after the other on
//! a worker thread, with progress, time left and cancel.
//!
//! A job keeps a COPY of the document made when it was added (later edits do not reach it), the
//! range, the format and the output. Frames come from one of two sources:
//! * [`GpuFrames`] (the window): its own compositor on the program's graphics device, posing
//!   one document in place frame by frame (layers that do not move keep their textures) and
//!   reading frames back through a ring of staging buffers, several frames in flight, so the
//!   copy back overlaps the composing of the next frames. No allocation per frame.
//! * [`CpuFrames`] (headless runs, or no graphics device): `document_at` and the reference
//!   compositor; the same picture on every machine, slower.
//!
//! The encoders (`nvp-video`) convert and compress on their own worker threads, in order.

use std::path::{Path, PathBuf};

use eframe::wgpu;
use nvp_core::Document;
use nvp_core::anim::{PoseReport, pose_into};
use nvp_video::{EncoderChoice, Frame, FrameSource, VideoFormat, VideoOptions};

use crate::animui::ExportRange;
use crate::app::Ui;
use crate::theme;

/// The program's graphics device, shared with export workers.
#[derive(Clone)]
pub struct GpuShare {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// Frames composed on the graphics card (see the module comment).
pub struct GpuFrames {
    gpu: GpuShare,
    doc: Document,
    report: PoseReport,
    compositor: nvp_gpu::Compositor,
    reader: nvp_gpu::FrameReader,
    first: i64,
    count: u64,
    /// The next frame to compose and submit.
    next: u64,
}

/// Frames in flight on the card.
const IN_FLIGHT: usize = 3;

impl GpuFrames {
    pub fn new(
        gpu: GpuShare,
        doc: Document,
        first: i64,
        count: u64,
        linear: bool,
    ) -> Result<GpuFrames, String> {
        let (w, h) = doc.canvas_size();
        let mut compositor = nvp_gpu::Compositor::new(&gpu.device);
        if w.max(h) > compositor.max_side() {
            return Err(
                "the canvas is longer than the graphics card can compose in one piece".into(),
            );
        }
        compositor.set_texture_budget(0);
        let mut reader = nvp_gpu::FrameReader::new(&gpu.device, (w, h), IN_FLIGHT, linear);
        // A float document's 8-bit frames go through its view transform (EXR and other linear
        // frames keep the working values).
        reader.set_scene_view(&gpu.device, doc.scene_view());
        Ok(GpuFrames {
            gpu,
            doc,
            report: PoseReport::default(),
            compositor,
            reader,
            first,
            count,
            next: 0,
        })
    }

    fn submit(&mut self, i: u64) -> Result<(), String> {
        let t = self.doc.anim().setup.fps.frame_time(self.first + i as i64);
        pose_into(&mut self.doc, t, &mut self.report);
        self.compositor
            .compose(&self.gpu.device, &self.gpu.queue, &self.doc);
        if !self.reader.submit(
            &self.gpu.device,
            &self.gpu.queue,
            &self.compositor,
            (i as usize) % IN_FLIGHT,
        ) {
            return Err("the frame could not be read back from the graphics card".into());
        }
        Ok(())
    }
}

impl FrameSource for GpuFrames {
    fn render(&mut self, index: u64, out: &mut Frame) -> Result<(), String> {
        while self.next < self.count && self.next < index + IN_FLIGHT as u64 {
            self.submit(self.next)?;
            self.next += 1;
        }
        self.reader.fetch(
            &self.gpu.device,
            (index as usize) % IN_FLIGHT,
            &mut out.rgba,
            &mut out.linear,
        )
    }

    fn lookahead(&self) -> usize {
        IN_FLIGHT
    }
}

/// Frames drawn by the reference compositor (see the module comment).
pub struct CpuFrames {
    doc: Document,
    report: PoseReport,
    first: i64,
}

impl CpuFrames {
    pub fn new(doc: Document, first: i64) -> CpuFrames {
        CpuFrames {
            doc,
            report: PoseReport::default(),
            first,
        }
    }
}

impl FrameSource for CpuFrames {
    fn render(&mut self, index: u64, out: &mut Frame) -> Result<(), String> {
        let t = self
            .doc
            .anim()
            .setup
            .fps
            .frame_time(self.first + index as i64);
        pose_into(&mut self.doc, t, &mut self.report);
        let pixels = nvp_raster::composite_document(&self.doc);
        let view = self.doc.scene_view();
        for (o, p) in out.rgba.as_chunks_mut::<4>().0.iter_mut().zip(&pixels) {
            let p = view.map_or(*p, |v| v.bake(*p, false));
            o.copy_from_slice(&nvp_color::linear_to_rgba8(p));
        }
        if out.wants_linear() {
            out.linear.copy_from_slice(&pixels);
        }
        Ok(())
    }
}

/// What a job is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Waiting,
    Running,
    Done(String),
    Failed(String),
    Cancelled,
}

impl JobState {
    pub fn word(&self) -> &'static str {
        match self {
            JobState::Waiting => "waiting",
            JobState::Running => "running",
            JobState::Done(_) => "done",
            JobState::Failed(_) => "failed",
            JobState::Cancelled => "cancelled",
        }
    }

    pub fn finished(&self) -> bool {
        !matches!(self, JobState::Waiting | JobState::Running)
    }
}

/// What to render: everything a job needs besides the document.
#[derive(Clone, Debug)]
pub struct JobSpec {
    pub format: VideoFormat,
    pub output: PathBuf,
    pub range: ExportRange,
    pub encoder: EncoderChoice,
    /// 0 (best) ..= 63.
    pub crf: u8,
    pub alpha: bool,
    pub background: [u8; 3],
    /// Sequences: 16 bits per channel.
    pub deep: bool,
    pub prores_xq: bool,
    /// GIF/APNG/WebP: plays, 0 = forever.
    pub loops: u16,
    /// Sequences: the start of the file names.
    pub stem: String,
    /// Put the timeline's sound in (where the format can hold it).
    pub sound: bool,
}

impl JobSpec {
    pub fn new(format: VideoFormat, output: PathBuf, range: ExportRange) -> JobSpec {
        JobSpec {
            format,
            output,
            range,
            encoder: EncoderChoice::Auto,
            crf: 18,
            alpha: true,
            background: [0, 0, 0],
            deep: false,
            prores_xq: false,
            loops: 0,
            stem: "frame".into(),
            sound: true,
        }
    }
}

/// One job of the queue.
pub struct QueueJob {
    pub id: u32,
    pub name: String,
    pub spec: JobSpec,
    pub state: JobState,
    doc: Option<Document>,
    run: Option<nvp_video::ExportJob>,
    /// Frames per second the job ran at (after it ran).
    pub speed: f64,
    pub frames: u64,
}

impl QueueJob {
    /// (frames done, total).
    pub fn progress(&self) -> (u64, u64) {
        match &self.run {
            Some(r) => r.progress(),
            None => (
                if self.state.finished() {
                    self.frames
                } else {
                    0
                },
                self.frames,
            ),
        }
    }

    pub fn eta_seconds(&self) -> Option<f64> {
        self.run.as_ref().and_then(|r| r.eta_seconds())
    }

    pub fn frames_per_second(&self) -> f64 {
        self.run
            .as_ref()
            .map_or(self.speed, |r| r.frames_per_second())
    }
}

/// The queue and its window.
pub struct RenderQueue {
    pub jobs: Vec<QueueJob>,
    next_id: u32,
    pub open: bool,
    /// The add-a-job form of the window.
    pub draft: Draft,
    /// Start jobs by themselves (off = the person presses Start).
    pub running: bool,
}

impl Default for RenderQueue {
    fn default() -> Self {
        RenderQueue {
            jobs: Vec::new(),
            next_id: 1,
            open: false,
            draft: Draft::default(),
            running: true,
        }
    }
}

/// The add-a-job form: simple by default, the rest under More.
#[derive(Clone, Debug)]
pub struct Draft {
    pub format: VideoFormat,
    pub folder: Option<PathBuf>,
    pub name: String,
    pub whole: bool,
    pub crf: u8,
    pub alpha: bool,
    pub more: bool,
}

impl Default for Draft {
    fn default() -> Self {
        Draft {
            format: VideoFormat::Mp4Av1,
            folder: None,
            name: String::new(),
            whole: false,
            crf: 18,
            alpha: true,
            more: false,
        }
    }
}

/// Most jobs kept in the list (finished ones are dropped first).
pub const MAX_JOBS: usize = 200;

impl Ui {
    /// The output a job of `format` gets by default: next to the document, named after it.
    pub fn render_default_output(&self, format: VideoFormat, folder: Option<&Path>) -> PathBuf {
        let dir = folder
            .map(Path::to_path_buf)
            .or_else(|| {
                self.current_path
                    .as_ref()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
            })
            .or_else(crate::api::pictures_dir)
            .unwrap_or_else(std::env::temp_dir);
        let name = self
            .current_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or_else(
                || "Animation".to_string(),
                |s| s.to_string_lossy().into_owned(),
            );
        nvp_video::default_output_path(&dir, &crate::animui::clean_stem(&name), format)
    }

    /// Checks a job and puts it at the end of the queue with a copy of the document now.
    pub fn render_queue_add(&mut self, spec: JobSpec) -> Result<u32, String> {
        if !self.has_document {
            return Err("open or create a document first".into());
        }
        nvp_video::format_available(spec.format)?;
        let range = spec
            .range
            .clamped(&self.doc)
            .ok_or("the range lies outside the timeline")?;
        if range.len() > crate::animui::MAX_EXPORT_FRAMES {
            return Err(format!(
                "at most {} frames per export",
                crate::animui::MAX_EXPORT_FRAMES
            ));
        }
        let parent = if spec.format.is_sequence() {
            Some(spec.output.as_path())
        } else {
            spec.output.parent()
        };
        if !parent.is_some_and(Path::is_dir) {
            return Err(format!(
                "the folder of {} does not exist",
                spec.output.display()
            ));
        }
        let (w, h) = self.doc.canvas_size();
        if !spec.format.is_sequence() && (w < 2 || h < 2) {
            return Err("the canvas is too small for a video".into());
        }
        if self.render_queue.jobs.len() >= MAX_JOBS {
            if let Some(i) = self
                .render_queue
                .jobs
                .iter()
                .position(|j| j.state.finished())
            {
                self.render_queue.jobs.remove(i);
            } else {
                return Err(format!("the queue holds at most {MAX_JOBS} jobs"));
            }
        }
        self.ensure_sharp_painter();
        let id = self.render_queue.next_id;
        self.render_queue.next_id += 1;
        let name = spec
            .output
            .file_name()
            .map_or_else(|| format!("Job {id}"), |n| n.to_string_lossy().into_owned());
        let frames = range.len() as u64;
        self.render_queue.jobs.push(QueueJob {
            id,
            name,
            spec: JobSpec { range, ..spec },
            state: JobState::Waiting,
            doc: Some(self.doc.clone()),
            run: None,
            speed: 0.0,
            frames,
        });
        Ok(id)
    }

    /// Cancels a job (a waiting one is dropped from the run, a running one stops after the
    /// frame it is on and leaves no file). False when there is no such unfinished job.
    pub fn render_queue_cancel(&mut self, id: u32) -> bool {
        let Some(j) = self.render_queue.jobs.iter_mut().find(|j| j.id == id) else {
            return false;
        };
        match &j.state {
            JobState::Waiting => {
                j.state = JobState::Cancelled;
                j.doc = None;
                true
            }
            JobState::Running => {
                if let Some(r) = &j.run {
                    r.cancel();
                }
                true
            }
            _ => false,
        }
    }

    /// Removes finished jobs from the list.
    pub fn render_queue_clear_finished(&mut self) {
        self.render_queue.jobs.retain(|j| !j.state.finished());
    }

    /// The options of a job's export (sound mixed in when wanted).
    fn render_options(&mut self, spec: &JobSpec, doc: &Document) -> VideoOptions {
        let (w, h) = doc.canvas_size();
        let fps = doc.anim().setup.fps;
        let count = spec.range.len() as u64;
        let mut o = VideoOptions::new(
            spec.format,
            spec.output.clone(),
            w,
            h,
            nvp_video::Fps {
                num: fps.num,
                den: fps.den,
            },
            count,
        );
        o.encoder = spec.encoder;
        o.crf = spec.crf;
        o.alpha = spec.alpha;
        o.background = spec.background;
        o.deep = spec.deep;
        o.prores_xq = spec.prores_xq;
        o.loops = spec.loops;
        o.stem = crate::animui::clean_stem(&spec.stem);
        o.first_number = spec.range.first;
        if spec.sound {
            o.sound = crate::audioui::mixdown(doc, &mut self.audio_cache, spec.range.first, count);
        }
        o
    }

    /// Starts the next waiting job when none runs, picks up finished ones. Called every frame
    /// (window and headless). True while a job runs.
    pub fn render_queue_tick(&mut self, ctx: &egui::Context) -> bool {
        let mut running = false;
        for j in &mut self.render_queue.jobs {
            if j.state != JobState::Running {
                continue;
            }
            let finished = j.run.as_ref().is_none_or(nvp_video::ExportJob::is_finished);
            if !finished {
                running = true;
                continue;
            }
            let Some(run) = j.run.take() else {
                j.state = JobState::Failed("the export stopped".into());
                continue;
            };
            j.speed = run.frames_per_second();
            let cancelled = run.is_cancelled();
            j.state = match run.join() {
                Ok(r) => JobState::Done(format!(
                    "{} frames, {:.1} MB",
                    r.frames,
                    r.bytes as f64 / 1e6
                )),
                Err(_) if cancelled => JobState::Cancelled,
                Err(e) => JobState::Failed(e.to_string()),
            };
            self.message = Some(format!("Render queue: {} {}", j.name, j.state.word()));
        }
        if !running
            && self.render_queue.running
            && let Some(i) = self
                .render_queue
                .jobs
                .iter()
                .position(|j| j.state == JobState::Waiting)
        {
            self.render_queue_start(i);
            running = true;
        }
        if running {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        running
    }

    /// The options of a job and the maker of its frame source (to run on a worker thread).
    #[allow(clippy::type_complexity)]
    pub fn render_job_parts(
        &mut self,
        mut job: QueueJob,
    ) -> Result<
        (
            VideoOptions,
            Box<dyn FnOnce() -> Result<Box<dyn FrameSource>, String> + Send>,
        ),
        String,
    > {
        let doc = job.doc.take().ok_or("the job lost its document")?;
        let spec = job.spec;
        let opts = self.render_options(&spec, &doc);
        let linear = spec.format.wants_linear(spec.deep);
        let gpu = self.gpu_share.clone();
        let first = spec.range.first;
        let count = spec.range.len() as u64;
        Ok((
            opts,
            Box::new(move || frame_source(gpu, doc, first, count, linear)),
        ))
    }

    fn render_queue_start(&mut self, i: usize) {
        let Some(doc) = self.render_queue.jobs[i].doc.take() else {
            self.render_queue.jobs[i].state = JobState::Failed("the job lost its document".into());
            return;
        };
        let spec = self.render_queue.jobs[i].spec.clone();
        let opts = self.render_options(&spec, &doc);
        let linear = spec.format.wants_linear(spec.deep);
        let gpu = self.gpu_share.clone();
        let first = spec.range.first;
        let count = spec.range.len() as u64;
        let run =
            nvp_video::spawn_export(opts, move || frame_source(gpu, doc, first, count, linear));
        let j = &mut self.render_queue.jobs[i];
        j.run = Some(run);
        j.state = JobState::Running;
    }
}

/// The frame source for a job: the graphics card when there is one, else the reference
/// compositor.
pub fn frame_source(
    gpu: Option<GpuShare>,
    doc: Document,
    first: i64,
    count: u64,
    linear: bool,
) -> Result<Box<dyn FrameSource>, String> {
    if let Some(g) = gpu {
        match GpuFrames::new(g, doc.clone(), first, count, linear) {
            Ok(s) => return Ok(Box::new(s)),
            Err(e) => eprintln!("render queue: {e}; drawing the frames on the processor"),
        }
    }
    Ok(Box::new(CpuFrames::new(doc, first)))
}

/// `mm:ss` (or `h:mm:ss`).
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The formats offered in the window: the usual ones first.
const SIMPLE_FORMATS: [VideoFormat; 6] = [
    VideoFormat::Mp4Av1,
    VideoFormat::WebmAv1,
    VideoFormat::ProRes4444,
    VideoFormat::Gif,
    VideoFormat::WebpAnim,
    VideoFormat::PngSeq,
];

/// Window > Render Queue: add jobs (format, range, where), see them run, cancel them.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.render_queue.open {
        return;
    }
    let mut open = true;
    let mut add = false;
    let mut cancel = None;
    let mut draft = app.render_queue.draft.clone();
    let win_id = egui::Id::new("Render Queue");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Render Queue"))
        .default_width(520.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(
                ui,
                "Render Queue",
                Some("Videos and picture sequences of the timeline"),
                true,
            ) {
                open = false;
            }
            crate::dialogshell::group_caption(ui, "Add a job");
            ui.horizontal(|ui| {
                ui.label("Format");
                let r = egui::ComboBox::from_id_salt("rq_format")
                    .selected_text(draft.format.label())
                    .show_ui(ui, |ui| {
                        let list: Vec<VideoFormat> = if draft.more {
                            VideoFormat::ALL.to_vec()
                        } else {
                            SIMPLE_FORMATS.to_vec()
                        };
                        for f in list {
                            let ok = nvp_video::format_available(f);
                            let r = ui.add_enabled(
                                ok.is_ok(),
                                egui::Button::selectable(draft.format == f, f.label()),
                            );
                            let r = match &ok {
                                Err(e) => r.on_disabled_hover_text(e.as_str()),
                                Ok(()) => r,
                            };
                            if r.clicked() {
                                draft.format = f;
                                ui.close();
                            }
                        }
                    });
                theme::label_as(r.response, "Format");
            });
            ui.horizontal(|ui| {
                ui.label("Frames");
                let r = ui.radio(!draft.whole, "Work area");
                if theme::label_as(r, "Work area").clicked() {
                    draft.whole = false;
                }
                let r = ui.radio(draft.whole, "Whole timeline");
                if theme::label_as(r, "Whole timeline").clicked() {
                    draft.whole = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Save in");
                let shown = draft.folder.as_ref().map_or_else(
                    || "Next to the document".to_string(),
                    |p| p.display().to_string(),
                );
                ui.label(egui::RichText::new(shown).color(theme::tokens().text_dim));
                let r = ui.button("Choose...");
                if theme::named(r, "Choose the folder").clicked() {
                    app.folder_target = Some(crate::app::FolderTarget::RenderQueue);
                    app.ask_for_path(crate::app::FileAction::PickFolder);
                }
            });
            let r = ui.checkbox(&mut draft.more, "More formats and settings");
            theme::label_as(r, "More formats and settings");
            if draft.more {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut draft.name)
                            .hint_text("as the document")
                            .desired_width(180.0),
                    );
                    theme::label_as(r, "Output name");
                });
                ui.horizontal(|ui| {
                    ui.label("Quality");
                    let mut q = f32::from(63 - draft.crf);
                    let r = ui.add(crate::slider::Slider::new(&mut q, 0.0..=63.0).integer());
                    if theme::label_as(r, "Quality").changed() {
                        draft.crf = 63 - q.round().clamp(0.0, 63.0) as u8;
                    }
                });
                let r = ui.checkbox(&mut draft.alpha, "Keep transparency where the format can");
                theme::label_as(r, "Keep transparency");
            }
            add = crate::dialogshell::footer(
                ui,
                |ui| {
                    if let Err(e) = nvp_video::format_available(draft.format) {
                        ui.label(egui::RichText::new(e).color(theme::tokens().warning));
                    }
                },
                |ui| {
                    ui.add(crate::dialogshell::primary_button("Add to queue"))
                        .clicked()
                },
            )
            .1;
            crate::dialogshell::group_caption(ui, "Jobs");
            if app.render_queue.jobs.is_empty() {
                ui.label(egui::RichText::new("No jobs yet.").color(theme::tokens().text_dim));
            }
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for j in &app.render_queue.jobs {
                        ui.horizontal(|ui| {
                            ui.label(&j.name);
                            let (done, total) = j.progress();
                            let text = match &j.state {
                                JobState::Running => {
                                    let eta = j
                                        .eta_seconds()
                                        .map_or(String::new(), |s| format!(", {} left", clock(s)));
                                    format!(
                                        "{done} of {total} frames, {:.1} fps{eta}",
                                        j.frames_per_second()
                                    )
                                }
                                JobState::Done(s) => format!("Done: {s} ({:.1} fps)", j.speed),
                                JobState::Failed(e) => format!("Failed: {e}"),
                                JobState::Waiting => "Waiting".into(),
                                JobState::Cancelled => "Cancelled".into(),
                            };
                            if j.state == JobState::Running {
                                let f = if total == 0 {
                                    0.0
                                } else {
                                    done as f32 / total as f32
                                };
                                ui.add(egui::ProgressBar::new(f).desired_width(120.0));
                            }
                            ui.label(egui::RichText::new(text).color(theme::tokens().text_dim));
                            if !j.state.finished() {
                                let r = ui.small_button("Cancel");
                                if theme::named(r, &format!("Cancel {}", j.name)).clicked() {
                                    cancel = Some(j.id);
                                }
                            }
                        });
                    }
                });
            if app.render_queue.jobs.iter().any(|j| j.state.finished()) {
                let r = ui.button("Clear finished");
                if theme::named(r, "Clear finished jobs").clicked() {
                    app.render_queue_clear_finished();
                }
            }
        });
    app.render_queue.draft = draft.clone();
    if !open {
        app.render_queue.open = false;
    }
    if let Some(id) = cancel {
        app.render_queue_cancel(id);
    }
    if add {
        let range = if draft.whole {
            ExportRange {
                first: 0,
                last: app.doc.anim().setup.frame_count() - 1,
            }
        } else {
            ExportRange::work_area(&app.doc)
        };
        let mut output = app.render_default_output(draft.format, draft.folder.as_deref());
        if !draft.name.trim().is_empty() {
            output = nvp_video::default_output_path(
                output.parent().unwrap_or(Path::new(".")),
                &crate::animui::clean_stem(&draft.name),
                draft.format,
            );
        }
        let mut spec = JobSpec::new(draft.format, output, range);
        spec.crf = draft.crf;
        spec.alpha = draft.alpha;
        spec.stem = crate::animui::clean_stem(if draft.name.is_empty() {
            "frame"
        } else {
            &draft.name
        });
        if draft.format.is_sequence() {
            let _ = std::fs::create_dir_all(&spec.output);
        }
        match app.render_queue_add(spec) {
            Ok(_) => app.message = Some("Added to the render queue".into()),
            Err(e) => app.message = Some(format!("Render queue: {e}")),
        }
    }
}

/// Shares the program's graphics device with export workers.
pub fn share_of(device: &wgpu::Device, queue: &wgpu::Queue) -> GpuShare {
    GpuShare {
        device: device.clone(),
        queue: queue.clone(),
    }
}
