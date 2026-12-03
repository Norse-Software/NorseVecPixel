//! Looking: pictures of the document, of one layer and of the program window, and exact pixel
//! values.

use std::sync::Arc;

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

/// The default longest side of a picture sent to an agent, and the most it may ask for.
const DEFAULT_SIDE: i64 = 1568;
const MAX_SIDE: i64 = 4096;

const SIZE: Param = Param::opt(
    "max_size",
    Ty::Int {
        min: 32,
        max: MAX_SIDE,
    },
    "Longest side of the picture in pixels (default 1568, at most 4096).",
);
const BACKGROUND: Param = Param::opt(
    "background",
    Ty::Enum(&["white", "black", "checker", "transparent"]),
    "What shows through transparent parts; default white.",
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "render_document",
        group: Group::Read,
        summary: "A picture of the document as it looks now (all visible layers).",
        help: "Returns a PNG. Use region to look closely at a part. The picture is made from \
               the document itself, not from the screen, so it does not depend on the zoom. Layers are \
               blended in linear light, so translucent light shapes and glows look stronger than \
               in viewers that blend in sRGB values (browsers): lower their opacity to match.",
        params: &[
            Param::opt("region", Ty::Rect, "Only this part of the canvas."),
            SIZE,
            BACKGROUND,
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: render_document,
    },
    Spec {
        name: "render_layer",
        group: Group::Read,
        summary: "A picture of one layer alone (with its styles), cut to where it has content.",
        help: "Returns a PNG.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            SIZE,
            BACKGROUND,
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: render_layer,
    },
    Spec {
        name: "render_screenshot",
        group: Group::Read,
        summary: "A picture of the program window as the person sees it (panels and all).",
        help: "Returns a PNG, taken a frame or two after the call. Shows other things the \
               document pictures do not: open dialogs, tool options, the zoom and selection \
               outlines.",
        params: &[SIZE],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: render_screenshot,
    },
    Spec {
        name: "pixel_sample",
        group: Group::Read,
        summary: "The exact colour of the picture at a point (an average over a small square).",
        help: "Returns the colour as #rrggbb and 0-255 numbers, with alpha, as the composite of \
               all visible layers.",
        params: &[
            Param::req(
                "x",
                Ty::Int {
                    min: 0,
                    max: 200_000,
                },
                "Canvas x.",
            ),
            Param::req(
                "y",
                Ty::Int {
                    min: 0,
                    max: 200_000,
                },
                "Canvas y.",
            ),
            Param::opt(
                "size",
                Ty::Int { min: 1, max: 101 },
                "Side of the square to average, odd; default 1.",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: pixel_sample,
    },
];

/// The last composite of the open document, kept while nothing changes.
pub struct Cache {
    revision: u64,
    epoch: u64,
    size: (u32, u32),
    pixels: Arc<Vec<[f32; 4]>>,
}

impl Cache {
    #[cfg(test)]
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

impl Ui {
    /// The picture of the whole document (linear, straight alpha), made again only when the
    /// document changed.
    pub(super) fn api_composite(&mut self) -> (Arc<Vec<[f32; 4]>>, (u32, u32)) {
        let size = self.doc.canvas_size();
        if let Some(c) = &self.api.cache
            && c.revision == self.doc.revision()
            && c.epoch == self.epoch
            && c.size == size
        {
            return (c.pixels.clone(), size);
        }
        let pixels = Arc::new(nvp_raster::composite_document(&self.doc));
        self.api.cache = Some(Cache {
            revision: self.doc.revision(),
            epoch: self.epoch,
            size,
            pixels: pixels.clone(),
        });
        (pixels, size)
    }
}

fn side(a: &Args) -> u32 {
    a.int("max_size").unwrap_or(DEFAULT_SIDE) as u32
}

/// Linear straight pixels to a PNG on the chosen background.
fn png_of(
    pixels: Vec<[f32; 4]>,
    w: u32,
    h: u32,
    background: &str,
    space: nvp_core::BlendSpace,
) -> Result<Vec<u8>, ApiError> {
    let mut pixels = pixels;
    match background {
        "transparent" => {}
        "checker" => {
            for (i, p) in pixels.iter_mut().enumerate() {
                let (x, y) = ((i as u32 % w) / 8, (i as u32 / w) / 8);
                let v = if (x + y) % 2 == 0 { 0.6 } else { 0.4 };
                let v = nvp_color::srgb_to_linear(v);
                let a = p[3];
                for c in p.iter_mut().take(3) {
                    *c = *c * a + v * (1.0 - a);
                }
                p[3] = 1.0;
            }
        }
        other => nvp_raster::flatten_on_in(
            &mut pixels,
            if other == "black" {
                [0, 0, 0]
            } else {
                [255, 255, 255]
            },
            space,
        ),
    }
    let mut data = Vec::with_capacity(pixels.len() * 4);
    for p in &pixels {
        data.extend_from_slice(&nvp_color::linear_to_rgba8(*p));
    }
    nvp_io::encode_png(&nvp_io::Rgba8Image {
        width: w,
        height: h,
        data,
        source_profile: None,
    })
    .map_err(|e| ApiError::new(e.to_string()))
}

fn render_document(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (pixels, (cw, ch)) = ui.api_composite();
    let region = a.rect("region").map_or((0, 0, cw, ch), |[x, y, w, h]| {
        (
            x.floor() as i32,
            y.floor() as i32,
            w.ceil().max(1.0) as u32,
            h.ceil().max(1.0) as u32,
        )
    });
    let longest = region.2.max(region.3).max(1);
    let scale = (side(a) as f32 / longest as f32).min(1.0);
    let (tw, th, out) = nvp_raster::crop_scale_in(
        &pixels,
        cw,
        ch,
        region,
        scale,
        MAX_SIDE as u32,
        ui.doc.blend_space(),
    )
    .ok_or_else(|| ApiError::new("the region is empty"))?;
    let png = png_of(
        out,
        tw,
        th,
        a.text("background").unwrap_or("white"),
        ui.doc.blend_space(),
    )?;
    Ok(Out::json(json!({
        "ok": true,
        "canvas": [cw, ch],
        "region": [region.0, region.1, region.2, region.3],
        "picture": [tw, th],
    }))
    .image(png))
}

fn render_layer(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let (cw, ch) = ui.doc.canvas_size();
    let b = ui
        .doc
        .canvas_bounds(id)
        .ok_or_else(|| ApiError::new(format!("layer {} has no content to draw", id.0)))?;
    let (x0, y0) = (b.x0.floor().max(0.0), b.y0.floor().max(0.0));
    let (x1, y1) = (b.x1.ceil().min(cw as f32), b.y1.ceil().min(ch as f32));
    if x1 <= x0 || y1 <= y0 {
        return Err(ApiError::new("the layer is outside the canvas"));
    }
    // The layer alone, even when it is hidden or sits in a hidden group.
    let mut shown = ui.doc.clone();
    let mut up = Some(id);
    while let Some(i) = up {
        if let Some(l) = shown.layer_mut(i) {
            l.visible = true;
            up = l.parent;
        } else {
            break;
        }
    }
    let pixels = nvp_raster::composite_layers(&shown, &[id]);
    let region = (x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32);
    let scale = (side(a) as f32 / region.2.max(region.3) as f32).min(1.0);
    let (tw, th, out) = nvp_raster::crop_scale_in(
        &pixels,
        cw,
        ch,
        region,
        scale,
        MAX_SIDE as u32,
        ui.doc.blend_space(),
    )
    .ok_or_else(|| ApiError::new("nothing to draw"))?;
    let png = png_of(
        out,
        tw,
        th,
        a.text("background").unwrap_or("white"),
        ui.doc.blend_space(),
    )?;
    Ok(Out::json(json!({
        "ok": true,
        "region": [region.0, region.1, region.2, region.3],
        "picture": [tw, th],
    }))
    .image(png))
}

fn render_screenshot(_: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    Ok(Out {
        value: json!({"ok": true}),
        images: Vec::new(),
        screenshot: Some(side(a)),
        ..Out::default()
    })
}

fn pixel_sample(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (pixels, (cw, ch)) = ui.api_composite();
    let (x, y) = (a.int("x").unwrap_or(0), a.int("y").unwrap_or(0));
    if x >= i64::from(cw) || y >= i64::from(ch) {
        return Err(ApiError::new(format!(
            "the canvas is {cw} x {ch}: that point is outside it"
        )));
    }
    let n = a.int("size").unwrap_or(1) | 1;
    let r = n / 2;
    let mut acc = [0.0f64; 4];
    let mut count = 0.0;
    for yy in (y - r).max(0)..=(y + r).min(i64::from(ch) - 1) {
        for xx in (x - r).max(0)..=(x + r).min(i64::from(cw) - 1) {
            let p = pixels[yy as usize * cw as usize + xx as usize];
            // Average premultiplied so that transparent pixels do not darken the result.
            for c in 0..3 {
                acc[c] += f64::from(p[c] * p[3]);
            }
            acc[3] += f64::from(p[3]);
            count += 1.0;
        }
    }
    let alpha = acc[3] / count;
    let lin = if acc[3] > 0.0 {
        [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3]]
    } else {
        [0.0; 3]
    };
    let px =
        nvp_color::linear_to_rgba8([lin[0] as f32, lin[1] as f32, lin[2] as f32, alpha as f32]);
    Ok(Out::json(json!({
        "ok": true,
        "x": x, "y": y, "size": n,
        "rgba": px,
        "hex": format!("#{:02x}{:02x}{:02x}{:02x}", px[0], px[1], px[2], px[3]),
    })))
}
