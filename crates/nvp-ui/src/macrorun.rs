//! Playing a macro: each step becomes commands on a document. Works on a plain `Document`
//! (no window), so the same code runs a macro on the open document and in batch processing.

use nvp_core::{
    AddAdjustmentLayer, AddFilterLayer, Adjustment, Command, Document, Filter, LayerId, LayerKind,
    LayerTarget, MacroStep, ReplaceDocument, SetTransform, StrokeRecorder, Transform,
};

/// Why a macro stopped.
#[derive(Debug, PartialEq)]
pub struct MacroError {
    /// The step that failed, counted from 1.
    pub step: usize,
    pub why: String,
}

impl std::fmt::Display for MacroError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "step {}: {}", self.step, self.why)
    }
}

/// Runs `steps` on `doc`. Every command is applied to `doc` and returned in order (so they can
/// be recorded as one undo step). When a step fails, the earlier ones are undone again and the
/// document is as it was.
pub fn run_steps(
    doc: &mut Document,
    steps: &[MacroStep],
) -> Result<Vec<Box<dyn Command>>, MacroError> {
    let mut done: Vec<Box<dyn Command>> = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        match run_step(doc, step) {
            Ok(mut cmds) => done.append(&mut cmds),
            Err(why) => {
                for c in done.iter_mut().rev() {
                    let _ = c.revert(doc);
                }
                return Err(MacroError { step: i + 1, why });
            }
        }
    }
    Ok(done)
}

fn apply(doc: &mut Document, mut cmd: Box<dyn Command>) -> Result<Box<dyn Command>, String> {
    cmd.apply(doc).map_err(|e| e.to_string())?;
    Ok(cmd)
}

fn run_step(doc: &mut Document, step: &MacroStep) -> Result<Vec<Box<dyn Command>>, String> {
    match step {
        MacroStep::Adjust { kind, params } => {
            let a = Adjustment::from_params(kind, params)
                .ok_or_else(|| format!("unknown adjustment \"{kind}\""))?;
            let cmd = AddAdjustmentLayer::new(None, Adjustment::label_of(kind), a);
            Ok(vec![apply(doc, Box::new(cmd))?])
        }
        MacroStep::LiveFilter { kind, params } => {
            let f = Filter::from_params(kind, params)
                .ok_or_else(|| format!("unknown filter \"{kind}\""))?;
            let cmd = AddFilterLayer::new(None, Filter::label_of(kind), f);
            Ok(vec![apply(doc, Box::new(cmd))?])
        }
        MacroStep::ApplyFilter {
            target,
            kind,
            params,
        } => {
            let filter = Filter::from_params(kind, params)
                .ok_or_else(|| format!("unknown filter \"{kind}\""))?;
            let layer = find_target(doc, target)?;
            let mut rec = StrokeRecorder::new(layer);
            let space = doc.blend_space();
            if let Some(img) = doc.pixels_mut(layer) {
                nvp_raster::filter::filter_pixels_in(img, &mut rec, &filter, None, space);
            }
            Ok(doc
                .pixels(layer)
                .and_then(|img| rec.finish(img))
                .map(|c| vec![Box::new(c.labelled("Filter")) as Box<dyn Command>])
                .unwrap_or_default())
        }
        MacroStep::Flatten => {
            let (w, h) = doc.canvas_size();
            Ok(vec![apply(
                doc,
                Box::new(flattened(doc, w, h, "Flatten", nvp_core::Resampler::Auto)?),
            )?])
        }
        MacroStep::Resize(to, how) => {
            let (w, h) = doc.canvas_size();
            let (nw, nh) = to.size_for(w, h);
            Ok(vec![apply(
                doc,
                Box::new(flattened(doc, nw, nh, "Resize image", *how)?),
            )?])
        }
        MacroStep::Flip { horizontal } => flip_all(doc, *horizontal),
    }
}

/// The topmost layer a `LayerTarget::Top` step would work on.
pub fn top_target(doc: &Document) -> Option<LayerId> {
    find_target(doc, &LayerTarget::Top).ok()
}

/// The layer a step works on.
fn find_target(doc: &Document, target: &LayerTarget) -> Result<LayerId, String> {
    let plain = |id: LayerId| {
        doc.layer(id)
            .is_some_and(|l| l.kind == LayerKind::Pixel && l.visible && !l.locked)
            && doc.text(id).is_none()
            && doc.table(id).is_none()
            && doc.imageframe(id).is_none()
            && doc.vector(id).is_none()
            && doc.warp(id).is_none()
    };
    match target {
        LayerTarget::Top => doc
            .walk()
            .into_iter()
            .rev()
            .find(|&id| plain(id))
            .ok_or_else(|| "there is no pixel layer to work on".to_string()),
        LayerTarget::Named(name) => doc
            .walk()
            .into_iter()
            .find(|&id| doc.layer(id).is_some_and(|l| &l.name == name))
            .filter(|&id| plain(id))
            .ok_or_else(|| format!("there is no editable pixel layer called \"{name}\"")),
    }
}

/// A command that makes the document one pixel layer holding the whole composited picture, at
/// `nw` x `nh` pixels. Keeps the title, author and resolution.
fn flattened(
    doc: &Document,
    nw: u32,
    nh: u32,
    label: &'static str,
    how: nvp_core::Resampler,
) -> Result<ReplaceDocument, String> {
    let (w, h) = doc.canvas_size();
    let all = nvp_raster::composite_document(doc);
    let pixels = if (nw, nh) == (w, h) {
        all
    } else {
        nvp_raster::crop_resize_in(&all, w, h, (0, 0, w, h), nw, nh, how, doc.blend_space())
            .ok_or_else(|| "the picture could not be resized".to_string())?
    };
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    for p in &pixels {
        rgba.extend_from_slice(&nvp_color::linear_to_rgba8(*p));
    }
    let mut new = Document::new(nw, nh, doc.dpi);
    let id = new
        .add_layer(None, "Background", LayerKind::Pixel)
        .map_err(|e| e.to_string())?;
    if let Some(img) = new.pixels_mut(id) {
        img.blit_rgba8(0, 0, nw, nh, &rgba);
    }
    new.set_info(doc.info().clone());
    Ok(ReplaceDocument::new(label, new))
}

/// Mirrors every top-level layer about the middle of the canvas.
fn flip_all(doc: &mut Document, horizontal: bool) -> Result<Vec<Box<dyn Command>>, String> {
    let (w, h) = doc.canvas_size();
    let centre = (w as f32 / 2.0, h as f32 / 2.0);
    let mirror = if horizontal {
        Transform::scale_about(-1.0, 1.0, centre)
    } else {
        Transform::scale_about(1.0, -1.0, centre)
    };
    let mut cmds: Vec<Box<dyn Command>> = Vec::new();
    for id in doc.roots().to_vec() {
        let Some(l) = doc.layer(id) else { continue };
        if matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter) {
            continue;
        }
        let cmd = SetTransform::new(id, l.transform.then(mirror));
        cmds.push(apply(doc, Box::new(cmd))?);
    }
    Ok(cmds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::ResizeTo;

    fn photo() -> Document {
        let mut doc = Document::new(40, 20, 72.0);
        let id = doc.add_layer(None, "Photo", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(id).unwrap();
        for y in 0..20 {
            for x in 0..40 {
                img.set_pixel(x, y, [(x * 6) as u8, (y * 12) as u8, 90, 255]);
            }
        }
        doc
    }

    #[test]
    fn resize_flattens_and_scales_keeping_proportions() {
        let mut doc = photo();
        let cmds = run_steps(
            &mut doc,
            &[MacroStep::Resize(
                ResizeTo::LongSide(20),
                nvp_core::Resampler::Auto,
            )],
        )
        .unwrap();
        assert_eq!(cmds.len(), 1);
        assert_eq!(doc.canvas_size(), (20, 10));
        assert_eq!(doc.walk().len(), 1);
    }

    #[test]
    fn a_macro_runs_on_any_document_and_undoes_as_one_step() {
        let steps = [
            MacroStep::Adjust {
                kind: "invert".into(),
                params: Adjustment::default_for("invert").unwrap().params(),
            },
            MacroStep::Flip { horizontal: true },
            MacroStep::Flatten,
        ];
        let mut doc = photo();
        let before = nvp_raster::composite_document(&doc);
        let cmds = run_steps(&mut doc, &steps).unwrap();
        let mut batch = nvp_core::Batch::applied("Macro", cmds);
        let after = nvp_raster::composite_document(&doc);
        assert_ne!(before, after);
        // Left and right swapped and inverted: the left-most pixel was dark red/black-ish.
        batch.revert(&mut doc).unwrap();
        assert_eq!(nvp_raster::composite_document(&doc), before);
        assert_eq!(doc.walk().len(), 1);
    }

    #[test]
    fn a_failing_step_leaves_the_document_as_it_was() {
        let mut doc = photo();
        let before = nvp_raster::composite_document(&doc);
        let steps = [
            MacroStep::Flip { horizontal: false },
            MacroStep::ApplyFilter {
                target: LayerTarget::Named("Nope".into()),
                kind: "gaussian_blur".into(),
                params: Filter::default_for("gaussian_blur").unwrap().params(),
            },
        ];
        let Err(e) = run_steps(&mut doc, &steps) else {
            panic!("the macro should fail")
        };
        assert_eq!(e.step, 2);
        assert!(e.why.contains("Nope"), "{e}");
        assert_eq!(nvp_raster::composite_document(&doc), before);
    }

    #[test]
    fn a_filter_step_changes_the_top_layer_pixels() {
        let mut doc = photo();
        let id = doc.walk()[0];
        let before = doc.pixels(id).unwrap().pixel(10, 10);
        let blur = Filter::GaussianBlur { radius: 3.0 };
        run_steps(
            &mut doc,
            &[MacroStep::ApplyFilter {
                target: LayerTarget::Top,
                kind: blur.kind().into(),
                params: blur.params(),
            }],
        )
        .unwrap();
        assert_ne!(doc.pixels(id).unwrap().pixel(10, 10), before);
    }
}
