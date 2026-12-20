//! Text animators applied to laid out glyphs (`nvp_core::textanim`): every glyph is moved,
//! scaled and turned about the middle of its baseline, faded, tinted, spaced out and blurred by
//! the amount the animators' range selectors give its character, word or line.
//!
//! Scale and turn go into the glyph's baseline direction (`Placed::rot`, whose length is the
//! scale); blur is made of a ring of faint copies around the glyph. Deterministic: the same
//! text and settings give the same glyphs on every machine.

use nvp_core::TextData;
use nvp_core::textanim::units_of;

use crate::layout::{Layout, Placed};

/// Copies around a glyph for its blur.
const BLUR_COPIES: usize = 6;

/// Applies the animators of `data` to the glyphs of `lay`.
pub(crate) fn apply(lay: &mut Layout, data: &TextData) {
    if data.animators.is_empty() || lay.glyphs.is_empty() {
        return;
    }
    let chars: Vec<char> = lay.chars.chars().collect();
    // Character number of every byte start (glyph texts are byte ranges of `chars`).
    let mut byte_to_char = vec![0u32; lay.chars.len() + 1];
    for (ci, (b, _)) in lay.chars.char_indices().enumerate() {
        byte_to_char[b] = ci as u32;
    }
    byte_to_char[lay.chars.len()] = chars.len() as u32;
    // The character of every glyph (a glyph without letters belongs to the one before).
    let mut glyph_char = Vec::with_capacity(lay.glyphs.len());
    let mut last = 0u32;
    for g in &lay.glyphs {
        if let Some((a, _)) = g.text {
            last = byte_to_char.get(a as usize).copied().unwrap_or(last);
        }
        glyph_char.push(last);
    }
    // Lines: a new baseline starts a new line.
    let mut lines = vec![0u32; chars.len()];
    let mut line = 0u32;
    let mut prev_y: Option<f32> = None;
    for (g, &c) in lay.glyphs.iter().zip(&glyph_char) {
        if let Some(y) = prev_y
            && (g.y - y).abs() > data.size * 0.5
            && g.rot == [1.0, 0.0]
        {
            line += 1;
        }
        prev_y = Some(g.y);
        if let Some(l) = lines.get_mut(c as usize) {
            *l = line;
        }
    }
    if data.spans.is_empty() {
        for g in &mut lay.glyphs {
            g.color = data.color;
        }
    }
    let n_glyphs = lay.glyphs.len();
    // Per glyph: offset, scale, turn (degrees), opacity factor, colour, tracking shift, blur.
    let mut dx = vec![0.0f32; n_glyphs];
    let mut dy = vec![0.0f32; n_glyphs];
    let mut scale = vec![1.0f32; n_glyphs];
    let mut turn = vec![0.0f32; n_glyphs];
    let mut alpha = vec![1.0f32; n_glyphs];
    let mut blur = vec![0.0f32; n_glyphs];
    let mut shift = vec![0.0f32; n_glyphs];
    let mut colour: Vec<[f32; 4]> = lay
        .glyphs
        .iter()
        .map(|g| g.color.map(|c| c as f32 / 255.0))
        .collect();
    let mut unit = Vec::new();
    for a in &data.animators {
        let n = units_of(&chars, &lines, a.units, &mut unit);
        let amount_of = |ci: u32| {
            let u = unit.get(ci as usize).copied().unwrap_or(0) as usize;
            a.amount(u, n)
        };
        // Tracking: every character adds its share to all characters after it on its line.
        if a.tracking != 0.0 {
            let mut acc = 0.0f32;
            let mut per_char = vec![0.0f32; chars.len()];
            let mut cur_line = u32::MAX;
            for ci in 0..chars.len() {
                if lines[ci] != cur_line {
                    cur_line = lines[ci];
                    acc = 0.0;
                }
                per_char[ci] = acc;
                acc += a.tracking * amount_of(ci as u32);
            }
            for (gi, &c) in glyph_char.iter().enumerate() {
                shift[gi] += per_char.get(c as usize).copied().unwrap_or(0.0);
            }
        }
        for (gi, &c) in glyph_char.iter().enumerate() {
            let k = amount_of(c);
            if k <= 0.0 {
                continue;
            }
            dx[gi] += a.position[0] * k;
            dy[gi] += a.position[1] * k;
            scale[gi] *= 1.0 + (a.scale - 1.0) * k;
            turn[gi] += a.rotation * k;
            alpha[gi] *= 1.0 + (a.opacity - 1.0) * k;
            blur[gi] += a.blur * k;
            let m = (a.colour[3] * k).clamp(0.0, 1.0);
            if m > 0.0 {
                for ch in 0..3 {
                    colour[gi][ch] += (a.colour[ch] - colour[gi][ch]) * m;
                }
            }
        }
    }
    let mut extra: Vec<Placed> = Vec::new();
    for (gi, g) in lay.glyphs.iter_mut().enumerate() {
        let len = (g.rot[0].hypot(g.rot[1])).max(1e-6);
        let (c0, s0) = (g.rot[0] / len, g.rot[1] / len);
        // Tracking moves along the baseline.
        g.x += c0 * shift[gi];
        g.y += s0 * shift[gi];
        // Turn and scale about the middle of the glyph's baseline.
        let half = g.adv / 2.0;
        let (px, py) = (g.x + c0 * half * len, g.y + s0 * half * len);
        let (st, ct) = turn[gi].to_radians().sin_cos();
        let (c1, s1) = (c0 * ct - s0 * st, s0 * ct + c0 * st);
        let k = len * scale[gi].max(0.0);
        g.rot = [c1 * k, s1 * k];
        g.x = px - c1 * half * k + dx[gi];
        g.y = py - s1 * half * k + dy[gi];
        let a = (colour[gi][3] * alpha[gi]).clamp(0.0, 1.0);
        let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        g.color = [
            to8(colour[gi][0]),
            to8(colour[gi][1]),
            to8(colour[gi][2]),
            to8(a),
        ];
        let b = blur[gi];
        if b >= 0.5 && g.color[3] > 0 {
            // A ring of faint copies; the glyph itself keeps less of its strength.
            let core = (a * 0.4).clamp(0.0, 1.0);
            let each = (a * 0.18).clamp(0.0, 1.0);
            g.color[3] = to8(core);
            for i in 0..BLUR_COPIES {
                let t = std::f32::consts::TAU * i as f32 / BLUR_COPIES as f32;
                let mut copy = *g;
                copy.x += t.cos() * b * 0.5;
                copy.y += t.sin() * b * 0.5;
                copy.color[3] = to8(each);
                extra.push(copy);
            }
        }
        if scale[gi] <= 0.0 {
            g.color[3] = 0;
        }
    }
    lay.glyphs.extend(extra);
}
