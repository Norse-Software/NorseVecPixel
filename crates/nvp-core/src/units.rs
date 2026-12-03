//! Units of measurement and conversion to pixels at a given resolution (dpi).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Px,
    Mm,
    Cm,
    In,
    Pt,
    Pc,
}

impl Unit {
    pub fn to_px(self, value: f64, dpi: f64) -> f64 {
        match self {
            Unit::Px => value,
            Unit::Mm => value / 25.4 * dpi,
            Unit::Cm => value / 2.54 * dpi,
            Unit::In => value * dpi,
            Unit::Pt => value / 72.0 * dpi,
            Unit::Pc => value / 6.0 * dpi,
        }
    }

    pub fn from_px(self, px: f64, dpi: f64) -> f64 {
        match self {
            Unit::Px => px,
            Unit::Mm => px / dpi * 25.4,
            Unit::Cm => px / dpi * 2.54,
            Unit::In => px / dpi,
            Unit::Pt => px / dpi * 72.0,
            Unit::Pc => px / dpi * 6.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a4_at_300_dpi() {
        // A4 is 210 x 297 mm; at 300 dpi that is about 2480 x 3508 px.
        assert_eq!(Unit::Mm.to_px(210.0, 300.0).round() as u32, 2480);
        assert_eq!(Unit::Mm.to_px(297.0, 300.0).round() as u32, 3508);
    }

    #[test]
    fn roundtrip_all_units() {
        for u in [Unit::Px, Unit::Mm, Unit::Cm, Unit::In, Unit::Pt, Unit::Pc] {
            let px = u.to_px(12.5, 144.0);
            assert!((u.from_px(px, 144.0) - 12.5).abs() < 1e-9);
        }
    }
}
