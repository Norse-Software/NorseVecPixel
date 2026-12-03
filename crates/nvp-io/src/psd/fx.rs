//! Layer effects (layer styles) from the blocks of the public PSD file format
//! specification: the object-based block `lfx2` (a descriptor) and the older fixed block `lrFX`.
//! Effects with a counterpart among our layer-style slots are carried over; the rest is
//! reported.
//!
//! The mapping of sizes is approximate: the format's "size" is the extent of the blur, ours is the
//! standard deviation of a Gaussian, so half the size is used.

use nvp_core::filter::{MAX_BLUR, MAX_OFFSET};
use nvp_core::{Filter, LayerEffects, OuterGlow};

use super::Cursor;
use super::desc::{self, Desc};

/// Reads the effects of a layer. `lfx2` is preferred when both blocks are present (modern
/// PSD writes both). Notes about what could not be carried over go to `notes`.
pub(crate) fn read(
    lrfx: Option<&[u8]>,
    lfx2: Option<&[u8]>,
    notes: &mut Vec<String>,
) -> Option<LayerEffects> {
    if let Some(d) = lfx2.and_then(desc::parse_tolerant) {
        return from_descriptor(&d, notes);
    }
    let fx = from_legacy(lrfx?, notes)?;
    notes.push(
        "Effects were read from the old fixed block; opacities are taken on the 0-255 scale".into(),
    );
    Some(fx)
}

fn offset(angle_deg: f64, distance: f64) -> (f32, f32) {
    // The light comes from `angle` (counterclockwise from the right); the shadow falls the
    // opposite way. The page's y axis points down.
    let a = angle_deg.to_radians();
    let lim = f64::from(MAX_OFFSET);
    (
        (-distance * a.cos()).clamp(-lim, lim) as f32,
        (distance * a.sin()).clamp(-lim, lim) as f32,
    )
}

fn sigma(blur_px: f64) -> f32 {
    (blur_px / 2.0).clamp(0.0, f64::from(MAX_BLUR)) as f32
}

fn unit(v: f64) -> f32 {
    (v / 100.0).clamp(0.0, 1.0) as f32
}

fn from_descriptor(d: &Desc, notes: &mut Vec<String>) -> Option<LayerEffects> {
    if d.boolean("masterFXSwitch") == Some(false) {
        return None;
    }
    let mut fx = LayerEffects::default();
    let on = |e: &Desc| e.boolean("enab").unwrap_or(true);
    let mut unusual_blend = false;
    let mut check_blend = |e: &Desc, key: &str, ok: &[&str]| {
        if let Some(m) = e.enum_(key)
            && !ok.contains(&m)
        {
            unusual_blend = true;
        }
    };

    if let Some(e) = d.obj("DrSh").filter(|e| on(e)) {
        check_blend(e, "Md  ", &["Nrml", "Mltp"]);
        let (dx, dy) = offset(e.num("lagl").unwrap_or(120.0), e.num("Dstn").unwrap_or(5.0));
        fx.drop_shadow = Some(Filter::DropShadow {
            color: e.colour("Clr ").unwrap_or([0.0; 3]),
            opacity: unit(e.num("Opct").unwrap_or(75.0)),
            size: sigma(e.num("blur").unwrap_or(5.0)),
            spread: unit(e.num("Ckmt").unwrap_or(0.0)),
            dx,
            dy,
        });
    }
    if let Some(e) = d.obj("IrSh").filter(|e| on(e)) {
        check_blend(e, "Md  ", &["Nrml", "Mltp"]);
        let (dx, dy) = offset(e.num("lagl").unwrap_or(120.0), e.num("Dstn").unwrap_or(5.0));
        fx.inner_shadow = Some(Filter::InnerShade {
            color: e.colour("Clr ").unwrap_or([0.0; 3]),
            opacity: unit(e.num("Opct").unwrap_or(75.0)),
            size: sigma(e.num("blur").unwrap_or(5.0)),
            choke: unit(e.num("Ckmt").unwrap_or(0.0)),
            dx,
            dy,
        });
    }
    if let Some(e) = d.obj("OrGl").filter(|e| on(e)) {
        check_blend(e, "Md  ", &["Nrml", "Scrn"]);
        fx.outer_glow = Some(
            OuterGlow {
                color: e.colour("Clr ").unwrap_or([1.0, 1.0, 0.75]),
                opacity: unit(e.num("Opct").unwrap_or(75.0)),
                size: sigma(e.num("blur").unwrap_or(5.0)),
                spread: unit(e.num("Ckmt").unwrap_or(0.0)),
            }
            .cleaned(),
        );
    }
    if let Some(e) = d.obj("IrGl").filter(|e| on(e)) {
        check_blend(e, "Md  ", &["Nrml", "Scrn"]);
        fx.inner_glow = Some(Filter::InnerShade {
            color: e.colour("Clr ").unwrap_or([1.0, 1.0, 0.75]),
            opacity: unit(e.num("Opct").unwrap_or(75.0)),
            size: sigma(e.num("blur").unwrap_or(5.0)),
            choke: unit(e.num("Ckmt").unwrap_or(0.0)),
            dx: 0.0,
            dy: 0.0,
        });
    }
    if let Some(e) = d.obj("SoFi").filter(|e| on(e)) {
        check_blend(e, "Md  ", &["Nrml"]);
        fx.color_overlay = Some(Filter::ColorOverlay {
            color: e.colour("Clr ").unwrap_or([1.0, 0.0, 0.0]),
            opacity: unit(e.num("Opct").unwrap_or(100.0)),
        });
    }
    if let Some(e) = d.obj("FrFX").filter(|e| on(e)) {
        match e.enum_("PntT") {
            Some("SClr") | None => {
                check_blend(e, "Md  ", &["Nrml"]);
                let width = e.num("Sz  ").unwrap_or(3.0);
                if width > 16.0 {
                    notes.push("A stroke wider than 16 pixels was made 16 pixels wide".into());
                }
                fx.stroke = Some(Filter::Stroke {
                    color: e.colour("Clr ").unwrap_or([0.0; 3]),
                    opacity: unit(e.num("Opct").unwrap_or(100.0)),
                    width: width.round().clamp(0.0, 16.0) as f32,
                    position: match e.enum_("Styl") {
                        Some("InsF") => 1,
                        Some("CtrF") => 2,
                        _ => 0,
                    },
                });
            }
            Some(_) => notes.push("A stroke filled with a gradient or pattern was skipped".into()),
        }
    }
    if let Some(e) = d.obj("GrFl").filter(|e| on(e)) {
        match gradient_ends(e) {
            Some((from, to)) => {
                if e.enum_("Type").is_some_and(|t| t != "Lnr ") {
                    notes.push("A non-linear gradient overlay was made linear".into());
                }
                let reverse = e.boolean("Rvrs").unwrap_or(false);
                let (from, to) = if reverse { (to, from) } else { (from, to) };
                fx.gradient_overlay = Some(Filter::GradientOverlay {
                    from,
                    to,
                    opacity: unit(e.num("Opct").unwrap_or(100.0)),
                    angle: (-e.num("Angl").unwrap_or(90.0)).rem_euclid(360.0) as f32,
                    bounds: [0.0; 4],
                });
            }
            None => notes.push("A gradient overlay could not be read".into()),
        }
    }
    if d.obj("patternFill").is_some_and(on) {
        notes.push("A pattern overlay was skipped (pattern pictures are not read)".into());
    }
    if let Some(e) = d.obj("ChFX").filter(|e| on(e)) {
        let (dx, dy) = offset(e.num("lagl").unwrap_or(19.0), e.num("Dstn").unwrap_or(11.0));
        fx.satin = Some(Filter::Satin {
            color: e.colour("Clr ").unwrap_or([0.0; 3]),
            opacity: unit(e.num("Opct").unwrap_or(50.0)),
            size: sigma(e.num("blur").unwrap_or(14.0)),
            spread: 0.0,
            dx,
            dy,
        });
    }
    if let Some(e) = d.obj("ebbl").filter(|e| on(e)) {
        if e.enum_("bvlS").is_some_and(|s| s != "InrB") {
            notes.push(
                "Outer bevel, emboss and pillow emboss were imported as an inner bevel".into(),
            );
        }
        let (dx, dy) = offset(e.num("lagl").unwrap_or(120.0), 3.0);
        fx.bevel = Some(Filter::Bevel {
            highlight: e.colour("hglC").unwrap_or([1.0; 3]),
            shadow: e.colour("sdwC").unwrap_or([0.0; 3]),
            highlight_opacity: unit(e.num("hglO").unwrap_or(75.0)),
            shadow_opacity: unit(e.num("sdwO").unwrap_or(75.0)),
            size: sigma(e.num("blur").unwrap_or(5.0)),
            depth: (e.num("srgR").unwrap_or(100.0) / 100.0).clamp(0.0, 5.0) as f32,
            dx,
            dy,
        });
    }
    if unusual_blend {
        notes.push(
            "Layer effects use Normal blending here; the blend modes of effects were not carried over"
                .into(),
        );
    }
    let fx = fx.cleaned();
    (fx != LayerEffects::default()).then_some(fx)
}

/// First and last colour of a gradient descriptor.
fn gradient_ends(e: &Desc) -> Option<([f32; 3], [f32; 3])> {
    let stops = e.obj("Grad")?.list("Clrs")?;
    let mut list: Vec<(f64, [f32; 3])> = Vec::new();
    for s in stops {
        if let desc::Value::Obj(o) = s {
            list.push((o.num("Lctn").unwrap_or(0.0), o.colour("Clr ")?));
        }
    }
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some((list.first()?.1, list.last()?.1))
}

// ---------------------------------------------------------------------------------------------
// The old fixed block
// ---------------------------------------------------------------------------------------------

/// A colour as the specification stores it: 2 bytes of colour space (0 = RGB) and four 16-bit
/// numbers. The high bytes are used.
fn colour10(c: &mut Cursor) -> Option<[f32; 3]> {
    let space = c.u16()?;
    let v = [c.u16()?, c.u16()?, c.u16()?, c.u16()?];
    if space != 0 {
        return Some([0.0; 3]);
    }
    Some([0, 1, 2].map(|i| f32::from(v[i] >> 8) / 255.0))
}

fn from_legacy(data: &[u8], notes: &mut Vec<String>) -> Option<LayerEffects> {
    let mut c = Cursor {
        bytes: data,
        pos: 0,
    };
    c.u16()?; // version
    let count = c.u16()? as usize;
    if count > 16 {
        return None;
    }
    let mut fx = LayerEffects::default();
    let mut common_visible = true;
    for _ in 0..count {
        if c.take(4)? != b"8BIM" {
            return None;
        }
        let key: [u8; 4] = c.take(4)?.try_into().ok()?;
        let size = c.u32()? as usize;
        let body = c.take(size)?;
        let mut b = Cursor {
            bytes: body,
            pos: 0,
        };
        let opacity = |v: u8| (f32::from(v) / 255.0).clamp(0.0, 1.0);
        match &key {
            b"cmnS" => {
                b.u32()?; // version
                common_visible = b.u8()? != 0;
            }
            b"dsdw" | b"isdw" => {
                b.u32()?; // version
                let blur = f64::from(b.u32()?);
                let intensity = f64::from(b.u32()?);
                let angle = f64::from(b.u32()? as i32);
                let distance = f64::from(b.u32()?);
                let colour = colour10(&mut b)?;
                b.take(8)?; // blend mode signature and key
                let enabled = b.u8()? != 0;
                b.u8()?; // use this angle in all effects
                let op = opacity(b.u8()?);
                if !enabled {
                    continue;
                }
                let (dx, dy) = offset(angle, distance);
                if &key == b"dsdw" {
                    fx.drop_shadow = Some(Filter::DropShadow {
                        color: colour,
                        opacity: op,
                        size: sigma(blur),
                        spread: unit(intensity),
                        dx,
                        dy,
                    });
                } else {
                    fx.inner_shadow = Some(Filter::InnerShade {
                        color: colour,
                        opacity: op,
                        size: sigma(blur),
                        choke: unit(intensity),
                        dx,
                        dy,
                    });
                }
            }
            b"oglw" | b"iglw" => {
                b.u32()?; // version
                let blur = f64::from(b.u32()?);
                let intensity = f64::from(b.u32()?);
                let colour = colour10(&mut b)?;
                b.take(8)?;
                let enabled = b.u8()? != 0;
                let op = opacity(b.u8()?);
                if !enabled {
                    continue;
                }
                if &key == b"oglw" {
                    fx.outer_glow = Some(
                        OuterGlow {
                            color: colour,
                            opacity: op,
                            size: sigma(blur),
                            spread: unit(intensity),
                        }
                        .cleaned(),
                    );
                } else {
                    fx.inner_glow = Some(Filter::InnerShade {
                        color: colour,
                        opacity: op,
                        size: sigma(blur),
                        choke: unit(intensity),
                        dx: 0.0,
                        dy: 0.0,
                    });
                }
            }
            b"bevl" => {
                b.u32()?; // version
                let angle = f64::from(b.u32()? as i32);
                let strength = f64::from(b.u32()?);
                let blur = f64::from(b.u32()?);
                b.take(16)?; // highlight and shadow blend modes
                let hl = colour10(&mut b)?;
                let sh = colour10(&mut b)?;
                b.u8()?; // bevel style
                let hl_op = opacity(b.u8()?);
                let sh_op = opacity(b.u8()?);
                let enabled = b.u8()? != 0;
                if !enabled {
                    continue;
                }
                let (dx, dy) = offset(angle, 3.0);
                fx.bevel = Some(Filter::Bevel {
                    highlight: hl,
                    shadow: sh,
                    highlight_opacity: hl_op,
                    shadow_opacity: sh_op,
                    size: sigma(blur),
                    depth: (strength / 100.0).clamp(0.0, 5.0) as f32,
                    dx,
                    dy,
                });
            }
            b"sofi" => {
                b.u32()?; // version
                b.take(8)?;
                let colour = colour10(&mut b)?;
                let op = opacity(b.u8()?);
                let enabled = b.u8()? != 0;
                if enabled {
                    fx.color_overlay = Some(Filter::ColorOverlay {
                        color: colour,
                        opacity: op,
                    });
                }
            }
            _ => {}
        }
    }
    if !common_visible {
        return None;
    }
    let _ = notes;
    let fx = fx.cleaned();
    (fx != LayerEffects::default()).then_some(fx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::psd::desc::build as b;

    #[test]
    fn modern_effects_become_style_slots() {
        let mut d = Vec::new();
        d.extend_from_slice(&0u32.to_be_bytes()); // version
        d.extend_from_slice(&16u32.to_be_bytes()); // descriptor version
        b::head(&mut d, "null", 4);
        b::boolean(&mut d, "masterFXSwitch", true);
        b::object(&mut d, "DrSh", "DrSh", 6);
        b::boolean(&mut d, "enab", true);
        b::colour(&mut d, "Clr ", [255.0, 0.0, 0.0]);
        b::unit(&mut d, "Opct", b"#Prc", 50.0);
        b::unit(&mut d, "lagl", b"#Ang", 90.0);
        b::unit(&mut d, "Dstn", b"#Pxl", 10.0);
        b::unit(&mut d, "blur", b"#Pxl", 8.0);
        b::object(&mut d, "FrFX", "FrFX", 6);
        b::boolean(&mut d, "enab", true);
        b::enumeration(&mut d, "Styl", "FStl", "InsF");
        b::enumeration(&mut d, "PntT", "FrFl", "SClr");
        b::unit(&mut d, "Sz  ", b"#Pxl", 4.0);
        b::colour(&mut d, "Clr ", [0.0, 255.0, 0.0]);
        b::unit(&mut d, "Opct", b"#Prc", 100.0);
        b::object(&mut d, "GrFl", "GrFl", 5);
        b::boolean(&mut d, "enab", true);
        b::unit(&mut d, "Opct", b"#Prc", 80.0);
        b::unit(&mut d, "Angl", b"#Ang", 90.0);
        b::enumeration(&mut d, "Type", "GrdT", "Lnr ");
        b::key(&mut d, "Grad", b"Objc");
        b::head(&mut d, "Grdn", 1);
        b::key(&mut d, "Clrs", b"VlLs");
        d.extend_from_slice(&2u32.to_be_bytes());
        for (loc, rgb) in [(0, [0.0, 0.0, 255.0]), (4096, [255.0, 255.0, 0.0])] {
            d.extend_from_slice(b"Objc");
            b::head(&mut d, "Clrt", 2);
            b::colour(&mut d, "Clr ", rgb);
            b::long(&mut d, "Lctn", loc);
        }
        b::object(&mut d, "SoFi", "SoFi", 3);
        b::boolean(&mut d, "enab", false);
        b::colour(&mut d, "Clr ", [1.0, 1.0, 1.0]);
        b::unit(&mut d, "Opct", b"#Prc", 100.0);
        let mut notes = Vec::new();
        let fx = read(None, Some(&d), &mut notes).expect("effects");
        // Light from 90 degrees (above): the shadow falls straight down.
        match fx.drop_shadow {
            Some(Filter::DropShadow {
                color,
                opacity,
                size,
                dx,
                dy,
                ..
            }) => {
                assert_eq!(color, [1.0, 0.0, 0.0]);
                assert!((opacity - 0.5).abs() < 1e-6 && (size - 4.0).abs() < 1e-6);
                assert!(dx.abs() < 1e-3 && (dy - 10.0).abs() < 1e-3, "{dx} {dy}");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            fx.stroke,
            Some(Filter::Stroke {
                position: 1,
                width,
                ..
            }) if (width - 4.0).abs() < 1e-6
        ));
        match fx.gradient_overlay {
            Some(Filter::GradientOverlay {
                from, to, angle, ..
            }) => {
                assert_eq!(from, [0.0, 0.0, 1.0]);
                assert_eq!(to, [1.0, 1.0, 0.0]);
                assert!((angle - 270.0).abs() < 1e-3);
            }
            other => panic!("{other:?}"),
        }
        assert!(
            fx.color_overlay.is_none(),
            "a switched-off effect is skipped"
        );
    }

    #[test]
    fn the_old_fixed_block_gives_a_drop_shadow_and_a_glow() {
        let mut data = Vec::new();
        data.extend_from_slice(&0u16.to_be_bytes());
        data.extend_from_slice(&2u16.to_be_bytes());
        let colour = |rgb: [u16; 3]| {
            let mut c = vec![0, 0];
            for v in rgb {
                c.extend_from_slice(&(v << 8).to_be_bytes());
            }
            c.extend_from_slice(&[0, 0]);
            c
        };
        // Drop shadow: version, blur 10, intensity 20, angle 90, distance 6, colour, mode, ...
        let mut ds = Vec::new();
        for v in [0u32, 10, 20, 90, 6] {
            ds.extend_from_slice(&v.to_be_bytes());
        }
        ds.extend_from_slice(&colour([0, 0, 255]));
        ds.extend_from_slice(b"8BIMmul ");
        ds.extend_from_slice(&[1, 1, 128]);
        data.extend_from_slice(b"8BIMdsdw");
        data.extend_from_slice(&(ds.len() as u32).to_be_bytes());
        data.extend_from_slice(&ds);
        let mut og = Vec::new();
        for v in [0u32, 6, 0] {
            og.extend_from_slice(&v.to_be_bytes());
        }
        og.extend_from_slice(&colour([255, 255, 0]));
        og.extend_from_slice(b"8BIMscrn");
        og.extend_from_slice(&[1, 255]);
        data.extend_from_slice(b"8BIMoglw");
        data.extend_from_slice(&(og.len() as u32).to_be_bytes());
        data.extend_from_slice(&og);
        let mut notes = Vec::new();
        let fx = read(Some(&data), None, &mut notes).expect("effects");
        assert!(matches!(
            fx.drop_shadow,
            Some(Filter::DropShadow { color, opacity, .. })
                if color == [0.0, 0.0, 1.0] && (opacity - 128.0 / 255.0).abs() < 1e-4
        ));
        assert!(fx.outer_glow.is_some());
        assert!(notes.iter().any(|n| n.contains("0-255")));
        // Damaged data never panics.
        for cut in 0..data.len() {
            let _ = read(Some(&data[..cut]), None, &mut Vec::new());
        }
    }
}
