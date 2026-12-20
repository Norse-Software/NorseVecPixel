//! How a document is meant to come out: its colour mode, the print profile it is aimed at, and
//! the soft proof used to look at it.
//!
//! The pixels of a document are always RGB (sRGB, in 8, 16 or 32 bits). The mode is the OUTPUT
//! INTENT: greyscale shows and exports the picture as grey, CMYK shows it as the print profile
//! would print it (a soft proof) and exports it as CMYK. Nothing in the layers changes.

use std::sync::Arc;

use crate::document::{DocError, Document};
use crate::history::Command;

/// The largest ICC profile a document keeps.
pub const MAX_PROFILE_BYTES: usize = 8 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorMode {
    #[default]
    Rgb,
    Gray,
    Cmyk,
    /// CIE Lab: the picture is shown as it is (Lab holds every sRGB colour) and colours are
    /// read and entered as Lab/LCh; exports stay RGB (a Lab TIFF is not written). Code 3: older
    /// programs read an unknown code as RGB.
    Lab,
}

impl ColorMode {
    pub const ALL: [ColorMode; 4] = [
        ColorMode::Rgb,
        ColorMode::Gray,
        ColorMode::Cmyk,
        ColorMode::Lab,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ColorMode::Rgb => "RGB",
            ColorMode::Gray => "Greyscale",
            ColorMode::Cmyk => "CMYK",
            ColorMode::Lab => "Lab",
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(c: u8) -> Option<Self> {
        Self::ALL.get(usize::from(c)).copied()
    }
}

/// How colours outside what a device can print are brought inside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Intent {
    #[default]
    Perceptual,
    Relative,
    Saturation,
    Absolute,
}

impl Intent {
    pub const ALL: [Intent; 4] = [
        Intent::Perceptual,
        Intent::Relative,
        Intent::Saturation,
        Intent::Absolute,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Intent::Perceptual => "Perceptual",
            Intent::Relative => "Relative colorimetric",
            Intent::Saturation => "Saturation",
            Intent::Absolute => "Absolute colorimetric",
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(c: u8) -> Option<Self> {
        Self::ALL.get(usize::from(c)).copied()
    }
}

/// An ICC profile with a name to show.
#[derive(Clone, Debug)]
pub struct IccData {
    pub name: String,
    pub bytes: Arc<Vec<u8>>,
}

impl PartialEq for IccData {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && (Arc::ptr_eq(&self.bytes, &other.bytes) || self.bytes == other.bytes)
    }
}

impl IccData {
    /// `None` when the profile is empty or too big to keep.
    pub fn new(name: &str, bytes: Vec<u8>) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > MAX_PROFILE_BYTES {
            return None;
        }
        let name: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
        Some(Self {
            name: if name.trim().is_empty() {
                "Profile".into()
            } else {
                name
            },
            bytes: Arc::new(bytes),
        })
    }
}

/// The colour space in which a document mixes its layers: opacity, masks, alpha between layers,
/// the blend modes, group modes, blurs and the other filters, layer effects and fill layers.
///
/// * `Linear`: in linear light (physically right; how documents made before this setting existed
///   are drawn, and always used by 32-bit float documents, see `Document::blend_space`).
/// * `Srgb`: on sRGB-encoded values, like web browsers, SVG and PDF viewers and the defaults of
///   the common photo and paint editors: 50 % black over white gives code 128. The default of
///   new 8-bit and 16-bit documents.
///
/// In `Srgb` the whole composite is done on encoded values (layer pixels are used as stored,
/// colour settings of filters and effects as typed); filters and adjustments that work on
/// displayed values see the same numbers in both spaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendSpace {
    #[default]
    Linear,
    Srgb,
}

impl BlendSpace {
    pub const ALL: [BlendSpace; 2] = [BlendSpace::Srgb, BlendSpace::Linear];

    /// The word used in files and by the agent API.
    pub fn code(self) -> &'static str {
        match self {
            BlendSpace::Linear => "linear",
            BlendSpace::Srgb => "srgb",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "linear" => Some(BlendSpace::Linear),
            "srgb" => Some(BlendSpace::Srgb),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BlendSpace::Linear => "Linear light",
            BlendSpace::Srgb => "sRGB (like most programs)",
        }
    }

    /// Whether the composite is worked out on sRGB-encoded values.
    pub fn is_encoded(self) -> bool {
        self == BlendSpace::Srgb
    }
}

/// The document's colour mode, print profile and proof settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColorSetup {
    pub mode: ColorMode,
    /// The space layers are mixed in (see `BlendSpace`). Absent in older files = linear.
    pub blend: BlendSpace,
    /// The CMYK profile of `ColorMode::Cmyk` documents.
    pub cmyk: Option<IccData>,
    /// A device to simulate on the screen (any profile; used when `proof_on`).
    pub proof: Option<IccData>,
    pub proof_on: bool,
    pub intent: Intent,
    /// Paint colours the proof device cannot reproduce.
    pub gamut_warning: bool,
    /// Working space and view transform of a 32-bit float document (`crate::scene`); ignored
    /// by 8-bit and 16-bit documents. Absent in older files = sRGB linear, Standard view.
    pub scene: crate::scene::SceneSetup,
}

impl ColorSetup {
    /// What the view must simulate: the CMYK profile in CMYK mode, else the proof profile when
    /// proofing is on.
    pub fn simulated(&self) -> Option<&IccData> {
        match self.mode {
            ColorMode::Cmyk if self.cmyk.is_some() => self.cmyk.as_ref(),
            _ => self.proof.as_ref().filter(|_| self.proof_on),
        }
    }

    /// Whether the view needs any transform (grey, a proof, or the CMYK simulation).
    pub fn changes_the_view(&self) -> bool {
        self.mode == ColorMode::Gray || self.simulated().is_some()
    }
}

impl Document {
    pub fn colour(&self) -> &ColorSetup {
        &self.colour
    }

    /// The space the document is composited in: the setting of `ColorSetup::blend`, except that
    /// 32-bit float documents always mix in linear light (HDR values above white have no
    /// sRGB-encoded form).
    pub fn blend_space(&self) -> BlendSpace {
        if self.is_float() {
            BlendSpace::Linear
        } else {
            self.colour.blend
        }
    }

    /// Replaces the setup (counts as a change of the document); returns the old one.
    pub fn set_colour(&mut self, setup: ColorSetup) -> ColorSetup {
        self.revision += 1;
        std::mem::replace(&mut self.colour, setup)
    }
}

/// Changes the colour mode and proof settings.
pub struct SetColour {
    new: ColorSetup,
    old: Option<ColorSetup>,
}

impl SetColour {
    pub fn new(setup: ColorSetup) -> Self {
        Self {
            new: setup,
            old: None,
        }
    }
}

impl Command for SetColour {
    fn label(&self) -> &str {
        "Colour mode"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        // The view of a float document is not an undo step (`Document::set_view_settings`):
        // it stays as it is now whatever this step sets or restores.
        let view = doc.colour().scene.view;
        let mut new = self.new.clone();
        new.scene.view = view;
        self.old = Some(doc.set_colour(new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(mut old) = self.old.take() {
            old.scene.view = doc.colour().scene.view;
            doc.set_colour(old);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_view_simulates_follows_the_mode() {
        let p = IccData::new("print", vec![1, 2, 3]).unwrap();
        let q = IccData::new("other", vec![4]).unwrap();
        let mut c = ColorSetup::default();
        assert!(!c.changes_the_view());
        c.proof = Some(q.clone());
        assert!(
            c.simulated().is_none(),
            "a proof that is switched off shows nothing"
        );
        c.proof_on = true;
        assert_eq!(c.simulated(), Some(&q));
        c.mode = ColorMode::Cmyk;
        assert!(
            c.simulated().is_some_and(|s| *s == q),
            "no CMYK profile yet: the proof stays"
        );
        c.cmyk = Some(p.clone());
        assert_eq!(c.simulated(), Some(&p), "CMYK shows the print profile");
        c.mode = ColorMode::Gray;
        c.proof_on = false;
        assert!(c.changes_the_view() && c.simulated().is_none());
        assert!(IccData::new("x", Vec::new()).is_none());
        assert!(IccData::new("x", vec![0; MAX_PROFILE_BYTES + 1]).is_none());
    }

    #[test]
    fn setting_the_colour_setup_is_undoable() {
        let mut doc = Document::new(10, 10, 72.0);
        let setup = ColorSetup {
            mode: ColorMode::Gray,
            ..Default::default()
        };
        let mut cmd = SetColour::new(setup);
        cmd.apply(&mut doc).unwrap();
        assert_eq!(doc.colour().mode, ColorMode::Gray);
        cmd.revert(&mut doc).unwrap();
        assert_eq!(doc.colour().mode, ColorMode::Rgb);
    }
}
