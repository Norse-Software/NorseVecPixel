//! Gradient presets: named colour-stop lists. The built-in ones are own work (plain colour
//! choices written down here); users add their own, saved by the program as text, one preset per
//! line.

use crate::fill::{MAX_STOPS, Stop};

/// Most presets a user file may hold.
pub const MAX_USER_PRESETS: usize = 200;
/// Longest preset name.
pub const MAX_NAME: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct GradientPreset {
    pub name: String,
    pub stops: Vec<Stop>,
}

fn hex(c: u32, pos: f32) -> Stop {
    Stop {
        pos,
        color: [
            ((c >> 16) & 255) as f32 / 255.0,
            ((c >> 8) & 255) as f32 / 255.0,
            (c & 255) as f32 / 255.0,
        ],
        alpha: 1.0,
    }
}

fn faded(c: u32, pos: f32, alpha: f32) -> Stop {
    Stop {
        alpha,
        ..hex(c, pos)
    }
}

fn preset(name: &str, stops: Vec<Stop>) -> GradientPreset {
    GradientPreset {
        name: name.into(),
        stops,
    }
}

/// Evenly spread stops from a list of colours.
fn spread(colours: &[u32]) -> Vec<Stop> {
    let n = colours.len().max(2) - 1;
    colours
        .iter()
        .enumerate()
        .map(|(i, c)| hex(*c, i as f32 / n as f32))
        .collect()
}

/// The presets that come with the program.
pub fn builtin() -> Vec<GradientPreset> {
    vec![
        preset("Sunset", spread(&[0x2b1055, 0xd4418e, 0xff7e5f, 0xfeb47b])),
        preset("Ocean", spread(&[0x021b3a, 0x0b6fa4, 0x7fdbda])),
        preset(
            "Metal",
            spread(&[0x6b6e73, 0xe8eaed, 0x8d9096, 0xf6f7f9, 0x5a5d62]),
        ),
        preset(
            "Rainbow",
            spread(&[0xe03131, 0xf59f00, 0x94d82d, 0x22b8cf, 0x4c6ef5, 0xbe4bdb]),
        ),
        preset("Greyscale", spread(&[0x000000, 0xffffff])),
        preset("Duotone: Midnight and Gold", spread(&[0x1b1f3b, 0xf4c95d])),
        preset("Duotone: Plum and Mint", spread(&[0x4a1a4f, 0xa7f3d0])),
        preset("Duotone: Coral and Teal", spread(&[0xff6b6b, 0x2ec4b6])),
        preset(
            "Fade out (black to clear)",
            vec![faded(0x000000, 0.0, 1.0), faded(0x000000, 1.0, 0.0)],
        ),
        preset(
            "Fade in (clear to white)",
            vec![faded(0xffffff, 0.0, 0.0), faded(0xffffff, 1.0, 1.0)],
        ),
        preset("Forest", spread(&[0x0b3d0b, 0x4f9d2d, 0xd8f3a1])),
        preset(
            "Fire",
            spread(&[0x1a0000, 0xb30000, 0xff6a00, 0xffd400, 0xfff7c2]),
        ),
        preset("Aurora", spread(&[0x0b1d3a, 0x1ec8a5, 0x8e5bff, 0x0b1d3a])),
        preset("Copper", spread(&[0x3b1d0f, 0xb4673a, 0xf0b48c, 0x8a4b2a])),
        preset("Ice", spread(&[0xe6f7ff, 0x8ecae6, 0x219ebc])),
    ]
}

fn clean_name(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Brings stops into range (sorted, 2..=`MAX_STOPS`); `None` when there are fewer than two.
pub fn clean_stops(mut stops: Vec<Stop>) -> Option<Vec<Stop>> {
    if stops.len() < 2 {
        return None;
    }
    stops.truncate(MAX_STOPS);
    let fix = |v: f32, d: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { d };
    for s in &mut stops {
        s.pos = fix(s.pos, 0.0);
        s.color = [
            fix(s.color[0], 0.5),
            fix(s.color[1], 0.5),
            fix(s.color[2], 0.5),
        ];
        s.alpha = fix(s.alpha, 1.0);
    }
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    Some(stops)
}

impl GradientPreset {
    /// A preset made safe: a clean name (not empty) and 2 to 8 sorted stops, or `None`.
    pub fn new(name: &str, stops: Vec<Stop>) -> Option<Self> {
        let name = clean_name(name);
        if name.is_empty() {
            return None;
        }
        Some(Self {
            name,
            stops: clean_stops(stops)?,
        })
    }
}

/// The presets as text: a line per preset, `name`, a tab, then stops `pos:r:g:b:a` (displayed
/// colour, 0..1) separated by spaces.
pub fn format(presets: &[GradientPreset]) -> String {
    let mut out = String::new();
    for p in presets {
        out.push_str(&p.name.replace(['\t', '\n', '\r'], " "));
        out.push('\t');
        let stops: Vec<String> = p
            .stops
            .iter()
            .map(|s| {
                format!(
                    "{:.4}:{:.4}:{:.4}:{:.4}:{:.4}",
                    s.pos, s.color[0], s.color[1], s.color[2], s.alpha
                )
            })
            .collect();
        out.push_str(&stops.join(" "));
        out.push('\n');
    }
    out
}

/// Reads presets written by `format`. Lines that do not make sense are skipped, a name repeated
/// in the file keeps the last one, and at most `MAX_USER_PRESETS` are read.
pub fn parse(text: &str) -> Vec<GradientPreset> {
    let mut out: Vec<GradientPreset> = Vec::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        let stops: Option<Vec<Stop>> = rest
            .split_whitespace()
            .map(|t| {
                let v: Vec<f32> = t.split(':').filter_map(|n| n.parse().ok()).collect();
                (v.len() == 5).then(|| Stop {
                    pos: v[0],
                    color: [v[1], v[2], v[3]],
                    alpha: v[4],
                })
            })
            .collect();
        let Some(p) = stops.and_then(|s| GradientPreset::new(name, s)) else {
            continue;
        };
        out.retain(|o| o.name != p.name);
        out.push(p);
        if out.len() >= MAX_USER_PRESETS {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_presets_are_valid_and_distinct() {
        let all = builtin();
        assert!(all.len() >= 10);
        for p in &all {
            assert!(!p.name.is_empty() && p.name.len() <= MAX_NAME, "{}", p.name);
            assert!((2..=MAX_STOPS).contains(&p.stops.len()), "{}", p.name);
            assert!(
                p.stops.windows(2).all(|w| w[0].pos <= w[1].pos),
                "{}",
                p.name
            );
            assert_eq!(p.stops[0].pos, 0.0, "{}", p.name);
            assert_eq!(p.stops[p.stops.len() - 1].pos, 1.0, "{}", p.name);
        }
        let mut names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all.len(), "names are unique");
    }

    #[test]
    fn presets_survive_a_round_trip_through_text() {
        let all = builtin();
        let back = parse(&format(&all));
        assert_eq!(back.len(), all.len());
        for (a, b) in all.iter().zip(&back) {
            assert_eq!(a.name, b.name);
            for (x, y) in a.stops.iter().zip(&b.stops) {
                assert!((x.pos - y.pos).abs() < 1e-4 && (x.alpha - y.alpha).abs() < 1e-4);
                for c in 0..3 {
                    assert!((x.color[c] - y.color[c]).abs() < 1e-4);
                }
            }
        }
    }

    #[test]
    fn damaged_text_is_skipped_or_made_safe() {
        let text = "no tab here\n\
                    one stop\t0:0:0:0:1\n\
                    bad numbers\t0:x:0:0:1 1:1:1:1:1\n\
                    ok\t1:1:1:1:1 0:0:0:0:1\n\
                    wild\t-5:9:9:9:9 7:0.5:0:0:1\n\
                    \t0:0:0:0:1 1:1:1:1:1\n";
        let got = parse(text);
        let names: Vec<&str> = got.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["ok", "wild"]);
        assert_eq!(got[0].stops[0].pos, 0.0, "sorted");
        for s in &got[1].stops {
            assert!(
                (0.0..=1.0).contains(&s.pos) && s.color.iter().all(|c| (0.0..=1.0).contains(c))
            );
        }
        assert!(GradientPreset::new("x", vec![]).is_none());
        assert!(GradientPreset::new("   ", builtin()[0].stops.clone()).is_none());
    }
}
