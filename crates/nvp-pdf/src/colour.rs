//! The colour space everything on the page is written in: RGB as the document has it, grey, or
//! CMYK ink amounts worked out through a CMYK ICC profile. Spot colours (Separation colour
//! spaces) are made here too.

use std::collections::HashMap;

use nvp_color::view::CmykTable;
use nvp_core::Intent;

/// How the colours of the page are written.
pub(crate) enum Space {
    Rgb,
    /// Luminance in linear light, written sRGB-encoded as DeviceGray.
    Gray,
    /// DeviceCMYK through the output profile. Solid colours are converted exactly (and kept),
    /// pictures through a table.
    Cmyk {
        icc: Vec<u8>,
        intent: Intent,
        table: CmykTable,
        exact: HashMap<[u8; 3], [f32; 4]>,
    },
}

/// The grey level (sRGB-encoded, 0..=1) of an sRGB colour: its luminance in linear light, the
/// same rule the grey view of the program uses.
pub(crate) fn grey_of(rgb: [u8; 3]) -> f32 {
    let l = rgb.map(|v| nvp_color::srgb_to_linear(f32::from(v) / 255.0));
    nvp_color::linear_to_srgb(0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]).clamp(0.0, 1.0)
}

impl Space {
    /// A CMYK space for `icc` (a CMYK profile), or why it cannot be used.
    pub(crate) fn cmyk(icc: &[u8], intent: Intent) -> Result<Space, String> {
        let table = CmykTable::new(icc, intent).map_err(|e| e.to_string())?;
        Ok(Space::Cmyk {
            icc: icc.to_vec(),
            intent,
            table,
            exact: HashMap::new(),
        })
    }

    /// Components per colour.
    pub(crate) fn n(&self) -> usize {
        match self {
            Space::Rgb => 3,
            Space::Gray => 1,
            Space::Cmyk { .. } => 4,
        }
    }

    /// One colour in this space, components 0..=1.
    pub(crate) fn solid(&mut self, rgb: [u8; 3]) -> Vec<f32> {
        match self {
            Space::Rgb => rgb.iter().map(|&v| f32::from(v) / 255.0).collect(),
            Space::Gray => vec![grey_of(rgb)],
            Space::Cmyk {
                icc,
                intent,
                table,
                exact,
            } => {
                if let Some(c) = exact.get(&rgb) {
                    return c.to_vec();
                }
                let lin = rgb.map(|v| nvp_color::srgb_to_linear(f32::from(v) / 255.0));
                let c =
                    nvp_color::view::encode_cmyk(&[[lin[0], lin[1], lin[2], 1.0]], icc, *intent)
                        .ok()
                        .and_then(|v| v.get(..4).map(|s| [s[0], s[1], s[2], s[3]]))
                        .unwrap_or_else(|| table.convert(rgb.map(|v| f32::from(v) / 255.0)));
                exact.insert(rgb, c);
                c.to_vec()
            }
        }
    }

    /// The colour of no ink at all (white paper) in this space.
    pub(crate) fn paper(&self) -> Vec<f32> {
        match self {
            Space::Rgb => vec![1.0; 3],
            Space::Gray => vec![1.0],
            Space::Cmyk { .. } => vec![0.0; 4],
        }
    }

    /// RGB8 samples (three bytes per pixel) as samples of this space.
    pub(crate) fn image(&self, rgb: &[u8]) -> Vec<u8> {
        match self {
            Space::Rgb => rgb.to_vec(),
            Space::Gray => rgb
                .as_chunks::<3>()
                .0
                .iter()
                .map(|p| (grey_of([p[0], p[1], p[2]]) * 255.0).round() as u8)
                .collect(),
            Space::Cmyk { table, .. } => table.convert_rgb8(rgb),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grey_keeps_white_black_and_weights_green_most() {
        assert!((grey_of([255, 255, 255]) - 1.0).abs() < 1e-4);
        assert!(grey_of([0, 0, 0]).abs() < 1e-4);
        assert!(grey_of([0, 255, 0]) > grey_of([255, 0, 0]));
        assert!(grey_of([255, 0, 0]) > grey_of([0, 0, 255]));
    }
}
