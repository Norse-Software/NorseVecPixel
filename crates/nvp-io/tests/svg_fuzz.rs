//! SVG robustness: drawings made at random from a small grammar (nested groups, `<use>` chains
//! and loops, absurd numbers, clip paths, masks, patterns and filters that point anywhere, giant
//! view boxes, thousands of paths) must import as shapes, or be refused, without a panic, within
//! a time budget and without running away with memory.
//!
//! `NVP_SVG_FUZZ_CASES=n` runs more cases (the default keeps the test short).

#![allow(clippy::unwrap_used)]

use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// A small repeatable random number generator.
/// The flag says whether this drawing may hold numbers beyond what the reader accepts (such
/// drawings are refused as a whole, so most drawings keep to big but allowed numbers).
struct Rng(u64, bool);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len() as u64) as usize]
    }
}

/// Numbers an attribute may get: ordinary ones mostly, now and then something hostile.
fn number(r: &mut Rng) -> String {
    match r.below(20) {
        0 => r
            .pick(&[
                "NaN", "inf", "-inf", "1e-45", "", "--3", "1e", "0x10", ".5.5", "1e+",
            ])
            .into(),
        1 if r.1 => r.pick(&["1e39", "-1e39", "3.4e38", "1e300"]).into(),
        1 => r
            .pick(&["1e9", "-1e9", "9e14", "-9e14", "123456789012", "0", "-0"])
            .into(),
        _ => format!("{}", (r.below(4000) as f32 - 1000.0) / 4.0),
    }
}

fn paint(r: &mut Rng, ids: usize) -> String {
    match r.below(8) {
        0 => "none".into(),
        1 | 2 => format!("url(#p{})", r.below(ids as u64 + 2)),
        3 => "currentColor".into(),
        _ => format!("#{:06x}", r.below(0xffffff)),
    }
}

fn transform(r: &mut Rng) -> String {
    match r.below(8) {
        0 => format!(r#" transform="scale({})""#, number(r)),
        1 => format!(
            r#" transform="rotate({} {} {})""#,
            number(r),
            number(r),
            number(r)
        ),
        2 => format!(
            r#" transform="matrix({} {} {} {} {} {})""#,
            number(r),
            number(r),
            number(r),
            number(r),
            number(r),
            number(r)
        ),
        3 => format!(
            r#" transform="translate({} {}) skewX({})""#,
            number(r),
            number(r),
            number(r)
        ),
        _ => String::new(),
    }
}

fn refs(r: &mut Rng, ids: usize) -> String {
    let mut s = String::new();
    for attr in ["clip-path", "mask", "filter"] {
        if r.below(6) == 0 {
            let _ = write!(s, r#" {attr}="url(#p{})""#, r.below(ids as u64 + 2));
        }
    }
    if r.below(5) == 0 {
        let _ = write!(s, r#" opacity="{}""#, number(r));
    }
    if r.below(9) == 0 {
        let _ = write!(
            s,
            r#" style="mix-blend-mode:{}""#,
            r.pick(&["multiply", "screen", "nonsense", "difference"])
        );
    }
    s
}

/// Markers at the ends (and sometimes the corners) of a line.
fn markers(r: &mut Rng, ids: usize) -> String {
    let mut s = String::new();
    for attr in ["marker-start", "marker-mid", "marker-end"] {
        if r.below(if attr == "marker-mid" { 9 } else { 3 }) == 0 {
            let _ = write!(s, r#" {attr}="url(#p{})""#, r.below(ids as u64 + 2));
        }
    }
    s
}

fn path_data(r: &mut Rng) -> String {
    let mut d = format!("M{} {}", number(r), number(r));
    for _ in 0..1 + r.below(12) {
        let _ = match r.below(6) {
            0 => write!(d, " L{} {}", number(r), number(r)),
            1 => write!(
                d,
                " C{} {} {} {} {} {}",
                number(r),
                number(r),
                number(r),
                number(r),
                number(r),
                number(r)
            ),
            2 => write!(
                d,
                " Q{} {} {} {}",
                number(r),
                number(r),
                number(r),
                number(r)
            ),
            3 => write!(
                d,
                " A{} {} {} 1 0 {} {}",
                number(r),
                number(r),
                number(r),
                number(r),
                number(r)
            ),
            4 => write!(d, " Z"),
            _ => write!(d, " h{} v{}", number(r), number(r)),
        };
    }
    d
}

/// One drawable element (maybe a group of more, `depth` levels down).
fn element(r: &mut Rng, out: &mut String, depth: u32, ids: usize, budget: &mut usize) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    let id = r.below(ids as u64 + 2);
    match r.below(if depth == 0 { 7 } else { 9 }) {
        0 => {
            let _ = write!(
                out,
                r#"<rect id="e{id}" x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{}" stroke="{}" stroke-width="{}" stroke-dasharray="{} {}"{}{}/>"#,
                number(r),
                number(r),
                number(r),
                number(r),
                number(r),
                paint(r, ids),
                paint(r, ids),
                number(r),
                number(r),
                number(r),
                transform(r),
                refs(r, ids)
            );
        }
        1 => {
            let _ = write!(
                out,
                r#"<circle cx="{}" cy="{}" r="{}" fill="{}"{}{}/>"#,
                number(r),
                number(r),
                number(r),
                paint(r, ids),
                transform(r),
                refs(r, ids)
            );
        }
        2 if r.below(3) == 0 => {
            // A line (no middle vertex: mid markers draw nothing on it).
            let _ = write!(
                out,
                r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{}" stroke-width="{}"{}{}/>"#,
                number(r),
                number(r),
                number(r),
                number(r),
                paint(r, ids),
                number(r),
                transform(r),
                markers(r, ids)
            );
        }
        2 | 3 => {
            let _ = write!(
                out,
                r#"<path d="{}" fill="{}" fill-rule="{}" stroke="{}" stroke-width="{}" stroke-linejoin="miter" stroke-miterlimit="{}" vector-effect="non-scaling-stroke"{}{}{}/>"#,
                path_data(r),
                paint(r, ids),
                r.pick(&["evenodd", "nonzero"]),
                paint(r, ids),
                number(r),
                number(r),
                transform(r),
                refs(r, ids),
                markers(r, ids)
            );
        }
        4 => {
            // A use of anything, also of an element around it (a loop) or of itself.
            let _ = write!(
                out,
                r##"<use id="u{id}" href="#{}{}" x="{}" y="{}"{}{}/>"##,
                r.pick(&["e", "g", "u", "p", "p"]),
                r.below(ids as u64 + 2),
                number(r),
                number(r),
                transform(r),
                r.pick(&["", "", " opacity=\"0.4\"", " fill=\"#0a0\"", " width=\"5\""])
            );
        }
        5 if r.below(8) == 0 => {
            // Text alone on a path of its own (may become a text-on-path layer); the path is
            // mostly of a sensible size (random numbers would make usvg's text layout refuse
            // nearly every drawing).
            let small = |r: &mut Rng| {
                if r.below(64) == 0 {
                    number(r)
                } else {
                    r.below(400).to_string()
                }
            };
            let d = match r.below(4) {
                0 => format!("M{} {} L{} {}", small(r), small(r), small(r), small(r)),
                1 => format!(
                    "M{} {} Q{} {} {} {} T{} {}",
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r)
                ),
                2 => format!(
                    "M{} {} C{} {} {} {} {} {} Z",
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r)
                ),
                _ => format!(
                    "M{} {} A{} {} 0 1 1 {} {} M{} {} L{} {}",
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r),
                    small(r)
                ),
            };
            let _ = write!(
                out,
                r##"<path id="tp{id}" d="{d}" fill="none"{}/><text x="{}" font-size="{}" text-anchor="{}"{}><textPath href="#{}{}" startOffset="{}"{}>{}</textPath></text>"##,
                r.pick(&[
                    "",
                    "",
                    " transform=\"rotate(30 100 100)\"",
                    " transform=\"scale(-2 0.5)\""
                ]),
                small(r),
                r.pick(&["12", "30", "1", "0.01", "500"]),
                r.pick(&["start", "middle", "end"]),
                r.pick(&[
                    "",
                    "",
                    " transform=\"translate(5 5) scale(3)\"",
                    " transform=\"skewX(30)\""
                ]),
                r.pick(&["tp", "tp", "tp", "tp", "tp", "tp", "tp", "e"]),
                r.below(ids as u64 + 2),
                r.pick(&["0", "50%", "-20", "1e6", "120%", "bogus"]),
                r.pick(&[
                    "",
                    " side=\"right\"",
                    " method=\"stretch\"",
                    " spacing=\"exact\" side=\"left\"",
                    " side=\"bogus\"",
                    " text-decoration=\"underline\"",
                    " dy=\"5\"",
                    " letter-spacing=\"3\""
                ]),
                r.pick(&[
                    "Along the line",
                    "",
                    "x",
                    "&amp; \u{202e}rtl",
                    "W W W W W W W W W W"
                ]),
            );
        }
        5 => {
            // Text that may become a text layer (plain tspans, anchors, decorations) or must
            // stay outlines (per-letter positions and turns, text on a path, strokes ...).
            let _ = write!(
                out,
                r##"<text x="{}" y="{}" font-size="{}" font-family="{}" text-anchor="{}" letter-spacing="{}"{}>{}<tspan {}="{}" font-weight="{}" fill="{}" text-decoration="{}">x</tspan>{}</text>"##,
                number(r),
                number(r),
                number(r),
                r.pick(&[
                    "sans-serif",
                    "NoSuchFont",
                    "",
                    "'DejaVu Sans', serif",
                    "monospace"
                ]),
                r.pick(&["start", "middle", "end", "bogus"]),
                number(r),
                r.pick(&[
                    "",
                    " rotate=\"10 20\"",
                    " stroke=\"red\"",
                    " baseline-shift=\"super\"",
                    " writing-mode=\"tb\"",
                    " xml:space=\"preserve\""
                ]),
                r.pick(&["Hi", "", "&amp;&lt;", "\u{202e}abc", "a\tb", "  spaced  "]),
                r.pick(&["dx", "x", "y", "dy", "font-size"]),
                number(r),
                r.pick(&["bold", "100", "900", "nonsense"]),
                paint(r, ids),
                r.pick(&["underline", "overline", "line-through", "none"]),
                if r.below(4) == 0 {
                    format!(
                        r##"<textPath href="#e{}">on a path</textPath>"##,
                        r.below(ids as u64 + 2)
                    )
                } else {
                    String::new()
                }
            );
        }
        6 => {
            let _ = write!(
                out,
                r#"<svg x="{}" y="{}" width="{}" height="{}" viewBox="{} {} {} {}"><rect width="10" height="10"/></svg>"#,
                number(r),
                number(r),
                number(r),
                number(r),
                number(r),
                number(r),
                number(r),
                number(r)
            );
        }
        _ => {
            let _ = write!(out, r#"<g id="g{id}"{}{}>"#, transform(r), refs(r, ids));
            for _ in 0..1 + r.below(4) {
                element(r, out, depth - 1, ids, budget);
            }
            out.push_str("</g>");
        }
    }
}

/// Definitions every element may point at: clip paths, masks, patterns, gradients and filters
/// named `p0..`, which may point at each other (also in loops).
fn defs(r: &mut Rng, ids: usize) -> String {
    let mut s = String::from("<defs>");
    for i in 0..ids {
        let inner = format!(
            r#"<rect width="{}" height="{}" fill="{}"{}/>"#,
            number(r),
            number(r),
            paint(r, ids),
            refs(r, ids)
        );
        let _ = match r.below(8) {
            6 => {
                // A symbol (maybe clipped to its viewport, maybe using others, also in loops)
                // that the `<use>`s below may show as instances.
                let nested = if r.below(3) == 0 {
                    format!(
                        r##"<use href="#p{}" x="{}" fill="{}"/>"##,
                        r.below(ids as u64),
                        number(r),
                        paint(r, ids)
                    )
                } else {
                    String::new()
                };
                write!(
                    s,
                    r#"<symbol id="p{i}"{}{}><title>Sym {i}</title>{inner}{nested}<path d="{}" stroke="{}" stroke-width="{}"{}/></symbol>"#,
                    r.pick(&[
                        "",
                        " overflow=\"visible\"",
                        " viewBox=\"0 0 10 10\"",
                        " viewBox=\"-5 -5 1e9 1\""
                    ]),
                    r.pick(&["", " opacity=\"0.5\"", " style=\"mix-blend-mode:multiply\""]),
                    path_data(r),
                    paint(r, ids),
                    number(r),
                    markers(r, ids)
                )
            }
            0 => write!(
                s,
                r#"<clipPath id="p{i}"{}>{inner}</clipPath>"#,
                refs(r, ids)
            ),
            1 => write!(
                s,
                r#"<mask id="p{i}" x="{}" width="{}">{inner}</mask>"#,
                number(r),
                number(r)
            ),
            2 => write!(
                s,
                r##"<pattern id="p{i}" width="{}" height="{}" patternUnits="userSpaceOnUse" href="#p{}"{}>{inner}</pattern>"##,
                number(r),
                number(r),
                r.below(ids as u64),
                transform(r).replace("transform", "patternTransform")
            ),
            3 => write!(
                s,
                r##"<linearGradient id="p{i}" spreadMethod="{}" href="#p{}" x1="{}" x2="{}"><stop offset="{}" stop-color="red"/><stop offset="{}" stop-color="blue"/></linearGradient>"##,
                r.pick(&["pad", "reflect", "repeat"]),
                r.below(ids as u64),
                number(r),
                number(r),
                number(r),
                number(r)
            ),
            4 => write!(
                s,
                r#"<filter id="p{i}" x="{}" y="{}" width="{}" height="{}"><feGaussianBlur stdDeviation="{}" result="b"/><feFlood flood-color="red"/><feComposite in2="b" operator="in"/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#,
                number(r),
                number(r),
                number(r),
                number(r),
                number(r)
            ),
            5 => write!(
                s,
                r#"<filter id="p{i}"><feTurbulence baseFrequency="{}" numOctaves="{}"/><feDisplacementMap in="SourceGraphic" scale="{}"/><feMorphology radius="{}"/><feConvolveMatrix order="{}" kernelMatrix="1 1 1 1 1 1 1 1 1"/></filter>"#,
                number(r),
                r.below(40),
                number(r),
                number(r),
                r.pick(&["3", "0", "1000", "-1"])
            ),
            _ => {
                // Half of the markers are triangles that may map onto arrowheads.
                // The rest are dots, squares, diamonds and open arrows that may map too.
                let colour = r.pick(&["context-stroke", "red", "#00f", "none", "bogus"]);
                let inner = match r.below(7) {
                    0 | 1 => format!(
                        r#"<path d="M0 0L{} {}L0 {}z" fill="{colour}"/>"#,
                        number(r),
                        number(r),
                        number(r),
                    ),
                    2 => format!(
                        r#"<circle cx="{}" cy="{}" r="{}" fill="{colour}"/>"#,
                        number(r),
                        number(r),
                        number(r)
                    ),
                    3 => format!(
                        r#"<rect x="{}" width="{}" height="{}" fill="{colour}"/>"#,
                        number(r),
                        number(r),
                        number(r)
                    ),
                    4 => format!(
                        r#"<polygon points="0,{} {},0 {},{} {},{}" fill="{colour}"/>"#,
                        number(r),
                        number(r),
                        number(r),
                        number(r),
                        number(r),
                        number(r)
                    ),
                    5 => format!(
                        r#"<polyline points="1,1 {},{} 1,{}" fill="none" stroke="{colour}" stroke-width="{}"/>"#,
                        number(r),
                        number(r),
                        number(r),
                        number(r)
                    ),
                    _ => inner,
                };
                write!(
                    s,
                    r#"<marker id="p{i}" viewBox="{}" refX="{}" refY="{}" markerUnits="{}" markerWidth="{}" markerHeight="{}" orient="{}">{inner}</marker>"#,
                    r.pick(&["0 0 10 10", "0 0 0 0", "1 2 3", "-5 -5 1e9 10", ""]),
                    number(r),
                    number(r),
                    r.pick(&["strokeWidth", "userSpaceOnUse"]),
                    number(r),
                    number(r),
                    r.pick(&["auto", "auto-start-reverse", "30"])
                )
            }
        };
    }
    s.push_str("</defs>");
    s
}

fn drawing(seed: u64) -> String {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, seed % 8 == 7);
    let ids = 1 + r.below(12) as usize;
    let (w, h) = match r.below(6) {
        0 => (number(&mut r), number(&mut r)),
        1 => ("1e9".to_string(), "1e9".to_string()),
        _ => (
            (50 + r.below(800)).to_string(),
            (50 + r.below(800)).to_string(),
        ),
    };
    let view = if r.below(4) == 0 {
        format!(
            r#" viewBox="{} {} {} {}" preserveAspectRatio="{}""#,
            number(&mut r),
            number(&mut r),
            number(&mut r),
            number(&mut r),
            r.pick(&["none", "xMidYMid slice", "xMaxYMin meet"])
        )
    } else {
        String::new()
    };
    let mut out =
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"{view}>"#);
    out.push_str(&defs(&mut r, ids));
    // Mostly small drawings, sometimes thousands of paths.
    let mut budget = if r.below(10) == 0 { 6000 } else { 60 };
    let depth = r.below(7) as u32;
    while budget > 0 {
        element(&mut r, &mut out, depth, ids, &mut budget);
    }
    out.push_str("</svg>");
    out
}

/// A gzip stream (an `.svgz`): header, deflate data, an empty trailer.
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
    out.extend(miniz_oxide::deflate::compress_to_vec(data, 1));
    out.extend_from_slice(&[0; 8]);
    out
}

/// Peak memory of this process so far (kB), where the system tells it.
fn peak_kb() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = s.lines().find(|l| l.starts_with("VmHWM:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

#[test]
fn random_svgs_from_a_grammar_never_panic_hang_or_run_away() {
    let cases: u64 = std::env::var("NVP_SVG_FUZZ_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(150);
    let budget = Duration::from_secs(20);
    let mut slowest = (Duration::ZERO, 0);
    let mut imported = 0;
    // `NVP_SVG_FUZZ_FROM=n` starts at drawing n (to look at one that failed).
    let from: u64 = std::env::var("NVP_SVG_FUZZ_FROM")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    for seed in from..cases {
        let svg = drawing(seed);
        if std::env::var_os("NVP_SVG_FUZZ_TRACE").is_some() {
            eprintln!("seed {seed}: {} bytes", svg.len());
            if let Some(dir) = std::env::var_os("NVP_SVG_FUZZ_DUMP") {
                std::fs::write(std::path::Path::new(&dir).join(format!("{seed}.svg")), &svg)
                    .unwrap();
            }
        }
        // One drawing in eleven arrives gzip-compressed (an .svgz).
        let bytes = if seed % 11 == 3 {
            gzip(svg.as_bytes())
        } else if seed % 11 == 7 {
            // ... and one more through the program's own gzip writer.
            nvp_io::svg::gzip_bytes(svg.as_bytes())
        } else {
            svg.clone().into_bytes()
        };
        let start = Instant::now();
        match nvp_io::svg_shapes::import_shapes_from_bytes(&bytes) {
            Ok(_) => imported += 1,
            Err(e) if std::env::var_os("NVP_SVG_FUZZ_TRACE").is_some() => {
                eprintln!("seed {seed}: refused: {e}");
            }
            Err(_) => {}
        }
        let took = start.elapsed();
        if took > slowest.0 {
            slowest = (took, seed);
        }
        assert!(took < budget, "seed {seed} took {took:?}");
        if let Some(kb) = peak_kb() {
            assert!(kb < 4 << 20, "seed {seed}: peak memory {kb} kB");
        }
    }
    // The grammar must not degenerate into drawings that are all refused at the door.
    let run = cases.saturating_sub(from);
    assert!(imported * 4 >= run, "only {imported} of {run} imported");
    eprintln!(
        "{run} drawings, {imported} imported as shapes, slowest {:?} (seed {}), peak {:?} kB",
        slowest.0,
        slowest.1,
        peak_kb()
    );
}

/// Two findings of the grammar test, each fixed: an `feMorphology` with a big radius made resvg
/// work for minutes (radius 400 on 500 px: 7 minutes, now refused by the filter budget), and a
/// huge `feTurbulence` base frequency overflowed an integer inside resvg (a panic, now an error).
#[test]
fn costly_or_crashing_filters_are_refused_quickly() {
    let head = r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500"><defs>"#;
    let tail = r##"</defs><rect width="400" height="400" fill="#f00" filter="url(#f)"/>
        <rect width="50" height="50" fill="#00f"/></svg>"##;
    for filter in [
        r#"<filter id="f"><feMorphology radius="400"/></filter>"#,
        r#"<filter id="f"><feMorphology radius="40"/></filter>"#,
        r#"<filter id="f"><feTurbulence baseFrequency="494" numOctaves="28"/></filter>"#,
        r#"<filter id="f"><feConvolveMatrix order="300" kernelMatrix="1"/></filter>"#,
        // A pattern whose ONE tile resvg would make at 250 000 px square (an allocation of
        // hundreds of GB that aborts the program; it cannot be caught). The filter id is there
        // so the rest of the case is the same.
        r##"<filter id="f"><feOffset dx="1"/></filter><pattern id="p" width="500" height="500" patternUnits="userSpaceOnUse" patternTransform="scale(500)"><rect width="9" height="9"/></pattern></defs><rect width="40" height="40" stroke="url(#p)" fill="url(#p)"/><defs>"##,
        // A filter under a map that stretches one axis and squeezes the other (determinant 1):
        // resvg's picture of the region would be 5 * 10^10 px wide (an aborting allocation).
        r##"<filter id="f"><feOffset dx="1"/></filter><filter id="g"><feFlood flood-color="red"/></filter></defs><rect width="40" height="40" transform="matrix(1e9 0 0 1e-9 0 0)" filter="url(#g)"/><defs>"##,
    ] {
        let svg = format!("{head}{filter}{tail}");
        let start = Instant::now();
        let r = nvp_io::svg_shapes::import_shapes_from_bytes(svg.as_bytes());
        let took = start.elapsed();
        assert!(took < Duration::from_secs(5), "{filter}: {took:?}");
        // The plain square is still there when the import works at all.
        if let Ok(found) = r {
            assert!(found.stats().shapes >= 1, "{filter}");
        }
        // The picture fallback answers quickly too.
        let path = std::env::temp_dir().join(format!("nvp-svgfuzz-{}.svg", std::process::id()));
        std::fs::write(&path, &svg).unwrap();
        let start = Instant::now();
        let _ = nvp_io::svg::rasterize(&path, None);
        std::fs::remove_file(&path).ok();
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{filter}: picture"
        );
    }
}

/// `NVP_SVG_FILE=a.svg:b.svg cargo test -p nvp-io --test svg_fuzz timed -- --ignored --nocapture`:
/// how long each file takes to import as shapes.
#[test]
#[ignore = "a measurement of files named by NVP_SVG_FILE"]
fn timed_import_of_files() {
    let Ok(list) = std::env::var("NVP_SVG_FILE") else {
        return;
    };
    for f in list.split(':') {
        eprintln!("{f} ...");
        if std::env::var_os("NVP_SVG_PARSE_ONLY").is_some() {
            let start = Instant::now();
            let r = nvp_io::svg::natural_size(std::path::Path::new(f));
            eprintln!("{f}: parsed {:?} in {:?}", r.is_ok(), start.elapsed());
            continue;
        }
        let start = Instant::now();
        let r = nvp_io::svg_shapes::import_shapes(std::path::Path::new(f));
        eprintln!(
            "{f}: {:?} in {:?}",
            r.map(|s| s.stats()).map_err(|e| e.to_string()),
            start.elapsed()
        );
    }
}

/// `<use>` that copies a group of ten copies of a group of ten copies ...: the "billion laughs"
/// of SVG. usvg expands every copy, so the depth that is still harmless is measured here.
#[test]
fn use_chains_that_multiply_are_capped_or_refused_quickly() {
    for depth in 1..=6u32 {
        let mut svg = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><defs><g id="l0"><rect width="1" height="1"/></g>"#,
        );
        for d in 1..=depth {
            let _ = write!(svg, r#"<g id="l{d}">"#);
            for k in 0..10 {
                let _ = write!(svg, r##"<use href="#l{}" x="{}"/>"##, d - 1, k);
            }
            svg.push_str("</g>");
        }
        let _ = write!(svg, r##"</defs><use href="#l{depth}"/></svg>"##);
        let start = Instant::now();
        let r = nvp_io::svg_shapes::import_shapes_from_bytes(svg.as_bytes());
        let took = start.elapsed();
        eprintln!(
            "depth {depth} (10^{depth} copies): {:?} in {took:?}",
            r.as_ref()
                .map(|s| s.stats().shapes)
                .map_err(|e| e.to_string())
        );
        assert!(
            took < Duration::from_secs(30),
            "depth {depth} took {took:?}"
        );
    }
}

/// A "billion laughs" of `<use>` copies is counted on the plain XML and refused at once, with a
/// clear message, before usvg builds a tree of millions of nodes.
#[test]
fn a_use_bomb_is_refused_before_usvg_expands_it() {
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><defs><g id="l0"><rect width="1" height="1"/></g>"#,
    );
    for d in 1..=12u32 {
        let _ = write!(svg, r#"<g id="l{d}">"#);
        for _ in 0..10 {
            let _ = write!(svg, r##"<use href="#l{}"/>"##, d - 1);
        }
        svg.push_str("</g>");
    }
    svg.push_str(r##"</defs><use href="#l12"/></svg>"##);
    let start = Instant::now();
    let e = nvp_io::svg_shapes::import_shapes_from_bytes(svg.as_bytes())
        .err()
        .expect("refused");
    assert!(e.to_string().contains("too many elements"), "{e}");
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "{:?}",
        start.elapsed()
    );
    // The picture fallback refuses it the same way (it goes through the same reader).
    let dir = std::env::temp_dir().join(format!("nvp-usebomb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bomb.svg");
    std::fs::write(&file, &svg).unwrap();
    assert!(nvp_io::svg::rasterize(&file, None).is_err());
    let _ = std::fs::remove_dir_all(dir);
}
