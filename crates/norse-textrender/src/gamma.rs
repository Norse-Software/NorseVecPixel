//! Alpha correction of glyph coverage: gamma and an "enhanced contrast" curve, as one pure function and as
//! 256-entry tables per (text colour, [`Params`]).
//!
//! ```text
//! k_eff = k · clamp(4 · (taper − (0.30 r + 0.59 g + 0.11 b)), 0, 1)     // less contrast for light text
//! a1    = a · (k_eff + 1) / (a · k_eff + 1)                              // enhanced contrast
//! f     = 0.25 r + 0.5 g + 0.25 b        (greyscale; LCD: the channel's own value)
//! a2    = a1 + a1 · (1 − a1) · ((g0 · f + g1) · a1 + (g2 · f + g3))      // alpha correction (gamma row)
//! pixel = lerp(background, text colour, a2)   in sRGB values, an ordinary blend
//! ```
//!
//! Only the coverage and the text colour go in, never the background: a CPU blit and a GPU fragment shader give
//! the same result, also over translucent layers. Glyph atlases keep raw coverage (one atlas for every colour); the
//! correction is applied when blending. So the blend must happen on sRGB-encoded values (a non-sRGB framebuffer,
//! or a CPU buffer of sRGB bytes).
//!
//! * [`correct`] is the reference (f32). A GPU painter uses [`ShaderParams`] (the same constants per text colour);
//!   compare against [`correct_u8`] (±1).
//! * [`Luts`] are what a blit looks up: the corrected coverage times the text's alpha, so the blit does one table
//!   load per pixel. [`LutCache`] keeps 64 of them (LRU); a table costs about 1 µs to build and 256 B (grey) or
//!   1 KiB (with LCD).
//! * `None` params give the straight blend `cov · alpha / 255`, byte for byte.

// Source: the original engine's `src/text/gamma.rs`.

// DirectWrite's gamma rows (gamma 1.0 to 2.2 in steps of 0.1) for an encoded (non-sRGB framebuffer) target, from
// Microsoft's `gammaIncorrectTargetRatios` (Windows Terminal `src/renderer/atlas/dwrite_helpers.cpp`,
// lhecker/dwrite-hlsl `src/dwrite.cpp`; MIT, Copyright (c) Microsoft Corporation; notice in `NOTICE`). `ratios`
// below normalises them as Microsoft's `DWrite_GetGammaRatios` does.
const GAMMA_ROWS: [[f32; 4]; 13] = [
    [0.0000, -0.0000, 0.0000, -0.0000],
    [0.0166, -0.0807, 0.2227, -0.0751],
    [0.0350, -0.1760, 0.4325, -0.1370],
    [0.0543, -0.2821, 0.6302, -0.1876],
    [0.0739, -0.3963, 0.8167, -0.2287],
    [0.0933, -0.5161, 0.9926, -0.2616],
    [0.1121, -0.6395, 1.1588, -0.2877],
    [0.1300, -0.7649, 1.3159, -0.3080],
    [0.1469, -0.8911, 1.4644, -0.3234],
    [0.1627, -1.0170, 1.6051, -0.3347],
    [0.1773, -1.1420, 1.7385, -0.3426],
    [0.1908, -1.2652, 1.8650, -0.3476],
    [0.2031, -1.3864, 1.9851, -0.3501],
];

/// The blend parameters (`font.gamma`, `font.contrast`, `font.contrast_lcd`, `font.contrast_taper`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// 1.0..=2.2; the nearest of the 13 gamma rows is used.
    pub gamma: f32,
    /// Enhanced contrast of greyscale text (0..=4).
    pub contrast: f32,
    /// Enhanced contrast of LCD (subpixel) text (0..=4).
    pub contrast_lcd: f32,
    /// The text luminance where the contrast has fallen to 0 over a ramp 0.25 wide.
    pub taper: f32,
}

impl Params {
    /// The default (fitted against reference pictures).
    pub const BALANCED: Params = Params { gamma: 2.0, contrast: 1.0, contrast_lcd: 1.0, taper: 1.0 };
    /// Sharper and lighter.
    // DirectWrite's defaults.
    pub const CRISP: Params = Params { gamma: 1.8, contrast: 1.0, contrast_lcd: 0.5, taper: 0.75 };
    /// Near-linear light without contrast (the 2.2 row, k 0); works on a GPU and over translucent layers without
    /// reading the background.
    pub const SOFT: Params = Params { gamma: 2.2, contrast: 0.0, contrast_lcd: 0.0, taper: 0.75 };

    /// The bits of the values (a cache key).
    pub fn key(&self) -> [u32; 4] {
        [self.gamma.to_bits(), self.contrast.to_bits(), self.contrast_lcd.to_bits(), self.taper.to_bits()]
    }
}

/// The gamma ratios for `gamma`, normalised to the 8-bit coverage and colour scales.
pub fn ratios(gamma: f32) -> [f32; 4] {
    let i = ((gamma * 10.0 + 0.5) as i32).clamp(10, 22) as usize - 10;
    let n13 = 65536.0 / (255.0 * 255.0) * 4.0;
    let n24 = 256.0 / 255.0 * 4.0;
    let r = GAMMA_ROWS[i];
    [n13 * r[0] / 4.0, n24 * r[1] / 4.0, n13 * r[2] / 4.0, n24 * r[3] / 4.0]
}

/// The contrast in force for text colour `rgb` (0..1 each): `k`, tapered off for light text.
pub fn contrast_for(rgb: [f32; 3], k: f32, taper: f32) -> f32 {
    let light = 0.30 * rgb[0] + 0.59 * rgb[1] + 0.11 * rgb[2];
    k * (4.0 * (taper - light)).clamp(0.0, 1.0)
}

/// The grey intensity greyscale text is corrected with.
pub fn gray_intensity(rgb: [f32; 3]) -> f32 {
    0.25 * rgb[0] + 0.5 * rgb[1] + 0.25 * rgb[2]
}

/// The correction itself: coverage `a` (0..1), intensity `f`, contrast `k_eff`, gamma ratios `g`.
#[inline]
pub fn correct(a: f32, f: f32, k_eff: f32, g: [f32; 4]) -> f32 {
    let a1 = a * (k_eff + 1.0) / (a * k_eff + 1.0);
    (a1 + a1 * (1.0 - a1) * ((g[0] * f + g[1]) * a1 + (g[2] * f + g[3]))).clamp(0.0, 1.0)
}

/// `correct` on bytes: coverage `cov` of text colour `rgb`; `lcd`: `Some(channel)` for LCD text (the channel's
/// own value and `contrast_lcd`), `None` for greyscale. The reference the GPU shader is tested against (±1).
pub fn correct_u8(cov: u8, rgb: [u8; 3], p: &Params, lcd: Option<usize>) -> u8 {
    let fg = rgb.map(|v| v as f32 / 255.0);
    let (k, f) = match lcd {
        Some(ch) => (p.contrast_lcd, fg[ch.min(2)]),
        None => (p.contrast, gray_intensity(fg)),
    };
    (correct(cov as f32 / 255.0, f, contrast_for(fg, k, p.taper), ratios(p.gamma)) * 255.0).round() as u8
}

/// What a GPU fragment shader needs per text colour (an instance value) to apply the same correction:
/// `a' = correct(a, f[ch], k_eff, g)` with [`correct`]'s three lines. `f` is the same for all three channels in
/// greyscale text. `g` depends on the params only (a uniform).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShaderParams {
    pub f: [f32; 3],
    pub k_eff: f32,
    pub g: [f32; 4],
}

/// The shader constants for text colour `rgb` (straight, 0..255) with `p` (greyscale, or LCD per channel).
pub fn shader_params(rgb: [u8; 3], p: &Params, lcd: bool) -> ShaderParams {
    let fg = rgb.map(|v| v as f32 / 255.0);
    let (k, f) = if lcd { (p.contrast_lcd, fg) } else { (p.contrast, [gray_intensity(fg); 3]) };
    ShaderParams { f, k_eff: contrast_for(fg, k, p.taper), g: ratios(p.gamma) }
}

/// One text colour's tables: corrected coverage times the colour's alpha (`(a' · alpha + 127) / 255`).
pub struct Luts {
    pub gray: [u8; 256],
    /// Per screen channel (r, g, b), built the first time an LCD glyph is drawn in this colour.
    pub lcd: Option<Box<[[u8; 256]; 3]>>,
}

fn fold(a: f32, alpha: u32) -> u8 {
    let a8 = (a * 255.0).round() as u32;
    ((a8 * alpha + 127) / 255) as u8
}

/// The grey table of `rgba` (straight colour) with `p`; `None` = no correction (a straight blend).
pub fn gray_lut(rgba: [u8; 4], p: Option<&Params>) -> [u8; 256] {
    let alpha = rgba[3] as u32;
    let mut t = [0u8; 256];
    match p {
        None => {
            for (c, v) in t.iter_mut().enumerate() {
                *v = ((c as u32 * alpha + 127) / 255) as u8;
            }
        }
        Some(p) => {
            let fg = [rgba[0], rgba[1], rgba[2]].map(|v| v as f32 / 255.0);
            let (k, f, g) = (contrast_for(fg, p.contrast, p.taper), gray_intensity(fg), ratios(p.gamma));
            for (c, v) in t.iter_mut().enumerate() {
                *v = fold(correct(c as f32 / 255.0, f, k, g), alpha);
            }
        }
    }
    t
}

/// The three LCD tables of `rgba` with `p` (`None`: uncorrected).
pub fn lcd_luts(rgba: [u8; 4], p: Option<&Params>) -> [[u8; 256]; 3] {
    let alpha = rgba[3] as u32;
    let mut t = [[0u8; 256]; 3];
    match p {
        None => {
            for ch in &mut t {
                for (c, v) in ch.iter_mut().enumerate() {
                    *v = ((c as u32 * alpha + 127) / 255) as u8;
                }
            }
        }
        Some(p) => {
            let fg = [rgba[0], rgba[1], rgba[2]].map(|v| v as f32 / 255.0);
            let (k, g) = (contrast_for(fg, p.contrast_lcd, p.taper), ratios(p.gamma));
            for (ch, tab) in t.iter_mut().enumerate() {
                for (c, v) in tab.iter_mut().enumerate() {
                    *v = fold(correct(c as f32 / 255.0, fg[ch], k, g), alpha);
                }
            }
        }
    }
    t
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LutKey {
    rgba: [u8; 4],
    params: Option<[u32; 4]>,
}

/// The tables of the text colours in use: 64 entries, least recently used goes first. A lookup of the colour
/// drawn last is one compare; the rest is a scan of at most 64 keys (once per text run, never per pixel).
pub struct LutCache {
    keys: Vec<LutKey>,
    luts: Vec<Luts>,
    used: Vec<u64>,
    tick: u64,
    last: usize,
    pub hits: u64,
    pub builds: u64,
}

pub const LUT_CACHE_SIZE: usize = 64;

impl Default for LutCache {
    fn default() -> Self {
        Self::new()
    }
}

impl LutCache {
    pub fn new() -> LutCache {
        LutCache { keys: Vec::new(), luts: Vec::new(), used: Vec::new(), tick: 0, last: usize::MAX, hits: 0, builds: 0 }
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.luts.clear();
        self.used.clear();
        self.last = usize::MAX;
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The index of the tables of `rgba` with `p` (built when missing; `lcd`: with the LCD tables).
    pub fn index(&mut self, rgba: [u8; 4], p: Option<&Params>, lcd: bool) -> usize {
        let key = LutKey { rgba, params: p.map(Params::key) };
        self.tick += 1;
        let i = if self.last < self.keys.len() && self.keys[self.last] == key {
            self.hits += 1;
            self.last
        } else if let Some(i) = self.keys.iter().position(|k| *k == key) {
            self.hits += 1;
            i
        } else {
            self.builds += 1;
            let l = Luts { gray: gray_lut(rgba, p), lcd: None };
            if self.keys.len() < LUT_CACHE_SIZE {
                self.keys.push(key);
                self.luts.push(l);
                self.used.push(0);
                self.keys.len() - 1
            } else {
                let old = (0..self.used.len()).min_by_key(|&i| self.used[i]).unwrap_or(0);
                self.keys[old] = key;
                self.luts[old] = l;
                old
            }
        };
        if lcd && self.luts[i].lcd.is_none() {
            self.luts[i].lcd = Some(Box::new(lcd_luts(rgba, p)));
        }
        self.used[i] = self.tick;
        self.last = i;
        i
    }

    /// The tables at `i` (from [`LutCache::index`]).
    pub fn get(&self, i: usize) -> Option<&Luts> {
        self.luts.get(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> [u8; 3] {
        let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap();
        [(v >> 16) as u8, (v >> 8) as u8, v as u8]
    }

    fn three(c: &str, p: &Params) -> [u8; 3] {
        [64, 128, 192].map(|a| correct_u8(a, hex(c), p, None))
    }

    // The calibration's test values (coverage 64, 128, 192 in).
    #[test]
    fn t8_7_test_values() {
        assert_eq!(three("#ECEFF4", &Params::BALANCED), [129, 190, 224]);
        assert_eq!(three("#1D1F24", &Params::BALANCED), [67, 121, 185]);
        assert_eq!(three("#FFFFFF", &Params::BALANCED), [120, 187, 224]);
        assert_eq!(three("#ECEFF4", &Params::CRISP), [106, 171, 215]);
        assert_eq!(three("#1D1F24", &Params::CRISP), [72, 129, 191]);
    }

    #[test]
    fn tables_match_the_reference_and_fold_the_alpha() {
        for (c, p) in [("#ECEFF4", Params::BALANCED), ("#1D1F24", Params::CRISP), ("#3080FF", Params::SOFT)] {
            let rgb = hex(c);
            let t = gray_lut([rgb[0], rgb[1], rgb[2], 255], Some(&p));
            let l = lcd_luts([rgb[0], rgb[1], rgb[2], 255], Some(&p));
            for a in 0..=255u8 {
                assert_eq!(t[a as usize], correct_u8(a, rgb, &p, None));
                for (ch, lc) in l.iter().enumerate() {
                    assert_eq!(lc[a as usize], correct_u8(a, rgb, &p, Some(ch)));
                }
            }
            assert_eq!((t[0], t[255]), (0, 255), "no coverage stays none, full stays full");
            let half = gray_lut([rgb[0], rgb[1], rgb[2], 128], Some(&p));
            assert_eq!(half[255], 128);
            assert_eq!(half[128] as u32, (t[128] as u32 * 128 + 127) / 255);
        }
    }

    #[test]
    fn no_params_is_the_old_blend() {
        let t = gray_lut([10, 20, 30, 200], None);
        for c in 0..256u32 {
            assert_eq!(t[c as usize] as u32, (c * 200 + 127) / 255);
        }
    }

    #[test]
    fn shader_constants_give_the_same_values() {
        let rgb = hex("#ECEFF4");
        let s = shader_params(rgb, &Params::BALANCED, false);
        for a in [0u8, 1, 64, 128, 200, 255] {
            let v = (correct(a as f32 / 255.0, s.f[0], s.k_eff, s.g) * 255.0).round() as u8;
            assert_eq!(v, correct_u8(a, rgb, &Params::BALANCED, None));
        }
        let s = shader_params(rgb, &Params::BALANCED, true);
        assert_eq!(s.f, rgb.map(|v| v as f32 / 255.0));
    }

    #[test]
    fn light_text_gets_less_contrast_and_dark_text_more_weight() {
        // White text: no contrast left, alpha correction lifts it (thicker on dark backgrounds).
        assert_eq!(contrast_for([1.0; 3], 1.0, 1.0), 0.0);
        assert!(correct_u8(128, [255; 3], &Params::BALANCED, None) > 128);
        // Gamma 1.0 and no contrast is the identity.
        let id = Params { gamma: 1.0, contrast: 0.0, contrast_lcd: 0.0, taper: 0.75 };
        for a in 0..=255u8 {
            assert_eq!(correct_u8(a, [40, 40, 40], &id, None), a);
        }
    }

    #[test]
    fn the_cache_reuses_and_evicts_the_oldest() {
        let mut c = LutCache::new();
        let p = Params::BALANCED;
        let a = c.index([1, 2, 3, 255], Some(&p), false);
        assert_eq!(c.index([1, 2, 3, 255], Some(&p), false), a);
        assert_eq!((c.hits, c.builds), (1, 1));
        assert!(c.get(a).unwrap().lcd.is_none());
        c.index([1, 2, 3, 255], Some(&p), true);
        assert!(c.get(a).unwrap().lcd.is_some());
        // Other params are other tables.
        assert_ne!(c.index([1, 2, 3, 255], None, false), a);
        for i in 0..LUT_CACHE_SIZE as u8 {
            c.index([i, 0, 0, 255], Some(&p), false);
        }
        assert_eq!(c.len(), LUT_CACHE_SIZE);
        // [1,2,3] with BALANCED was used least recently: gone, built again.
        let b = c.builds;
        c.index([1, 2, 3, 255], Some(&p), false);
        assert_eq!(c.builds, b + 1);
    }
}
