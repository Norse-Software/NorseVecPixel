use std::sync::Arc;

use super::plan::ProblemKind;
use super::*;
use crate::anim::{AnimData, Key, NamedEase, PoseReport, Prop, Time, Value, XfParts, pose_into};
use crate::document::Document;
use crate::layer::{LayerId, LayerKind};

fn sec(s: f64) -> Time {
    Time::from_seconds(s)
}

/// Evaluates `text` on the opacity of a layer whose opacity is keyed 0 at 0 s to 1 at 2 s.
fn eval_on_opacity(text: &str, t: f64) -> Result<f64, String> {
    let (mut doc, id) = one_layer();
    let mut data = (*doc.anim_arc()).clone();
    let tr = data.track_mut(id, Prop::Opacity).unwrap();
    tr.put(Key::new(sec(0.0), [0.0; 4]), false);
    tr.put(Key::new(sec(2.0), [1.0, 0.0, 0.0, 0.0]), false);
    assert!(data.set_expression(&doc, id, Prop::Opacity, Some(text), sec(0.0)));
    doc.set_anim(Arc::new(data));
    let mut r = PoseReport::default();
    pose_into(&mut doc, sec(t), &mut r);
    let problems = r.expr.problems();
    if let Some(p) = problems.first() {
        return Err(p.error.to_string());
    }
    Ok(doc.layer(id).unwrap().opacity as f64)
}

fn one_layer() -> (Document, LayerId) {
    let mut doc = Document::new(800, 600, 72.0);
    let id = doc.add_layer(None, "A", LayerKind::Pixel).unwrap();
    (doc, id)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn numbers_names_and_functions_give_the_expected_values() {
    // Opacity is clamped to 0..1, so the values are shaped to land inside.
    let cases: &[(&str, f64, f64)] = &[
        ("0.25", 0.0, 0.25),
        ("value", 1.0, 0.5),
        ("value * 0.5", 2.0, 0.5),
        ("time / 4", 1.0, 0.25),
        ("1 / 2 ** 2", 0.0, 0.25),
        ("-2 ** 2 + 4.5", 0.0, 0.5),
        ("let a = 0.2\nlet b = a * 2\nb", 0.0, 0.4),
        ("x = 3; y = x % 2; y / 4", 0.0, 0.25),
        ("time > 1 ? 0.75 : 0.25", 1.5, 0.75),
        ("if (time > 1) { 0.9 } else { 0.1 }", 0.5, 0.1),
        ("if (time > 1) 0.9", 0.5, 0.25),
        ("clamp(5, 0, 0.6)", 0.0, 0.6),
        ("lerp(0, 1, 0.3)", 0.0, 0.3),
        ("smoothstep(0, 1, 0.5)", 0.0, 0.5),
        ("linear(time, 0, 4, 0, 1)", 1.0, 0.25),
        ("ease(time, 0, 2, 0, 1)", 1.0, 0.5),
        ("easeIn(0.5, 0, 1)", 0.0, 0.125),
        ("easeOut(0.5, 0, 1)", 0.0, 0.875),
        ("length([3, 4]) / 10", 0.0, 0.5),
        ("dot([1, 2], [3, 4]) / 100", 0.0, 0.11),
        ("cross([1, 0, 0], [0, 1, 0])[2] / 2", 0.0, 0.5),
        ("rotate([1, 0], 90)[1] / 2", 0.0, 0.5),
        ("normalize([0, 9]).y * 0.7", 0.0, 0.7),
        ("add([0.1, 0.2], [0.1, 0.1])[1]", 0.0, 0.3),
        ("max(0.1, 0.4, 0.3)", 0.0, 0.4),
        ("min(0.9, 0.4, 0.3)", 0.0, 0.3),
        ("round(0.4567, 2)", 0.0, 0.46),
        ("abs(-0.3) + floor(0.9) + ceil(0.1) - 1", 0.0, 0.3),
        ("sqrt(0.0625)", 0.0, 0.25),
        ("atan2(1, 1) / PI", 0.0, 0.25),
        ("degreesToRadians(90) / PI", 0.0, 0.5),
        ("mod(-1, 4) / 10", 0.0, 0.3),
        ("frame / 100", 1.0, 0.3),
        ("fps / 100", 0.0, 0.3),
        ("index / 2", 0.0, 0.5),
        ("count / 4", 0.0, 0.25),
        ("comp.width / 1600", 0.0, 0.5),
        ("numKeys / 4", 0.0, 0.5),
        ("key(2) / 2", 0.0, 0.5),
        ("keyTime(2) / 4", 0.0, 0.5),
        ("valueAtTime(1)", 2.0, 0.5),
        ("thisProperty * 0", 1.0, 0.0),
        ("hslToRgb([0, 1, 0.5])[0] * 0.5", 0.0, 0.5),
        ("true && 0.5", 0.0, 0.5),
        ("0 || 0.3", 0.0, 0.3),
        ("!0 * 0.4", 0.0, 0.4),
        ("[0.1, 0.2] == [0.1, 0.2] ? 0.6 : 0", 0.0, 0.6),
        ("// a comment\n/* and\nanother */ 0.35", 0.0, 0.35),
    ];
    for &(text, t, want) in cases {
        let got = eval_on_opacity(text, t).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert!(close(got, want), "{text} at {t}: {got} != {want}");
    }
}

#[test]
fn loops_repeat_the_keys_after_the_last_key() {
    // Keys 0 -> 1 over 0..2 s.
    assert!(close(eval_on_opacity("loopOut()", 3.0).unwrap(), 0.5));
    assert!(close(
        eval_on_opacity("loopOut(\"cycle\")", 4.5).unwrap(),
        0.25
    ));
    assert!(close(
        eval_on_opacity("loopOut(\"pingpong\")", 3.0).unwrap(),
        0.5
    ));
    assert!(close(
        eval_on_opacity("loopOut(\"pingpong\")", 2.5).unwrap(),
        0.75
    ));
    // Offset goes up by the step every cycle (clamped by opacity, so scale it down).
    assert!(close(
        eval_on_opacity("loopOut(\"offset\") / 4", 3.0).unwrap(),
        1.5 / 4.0
    ));
    // Continue keeps the speed of the last key.
    assert!(close(
        eval_on_opacity("loopOut(\"continue\") / 4", 3.0).unwrap(),
        1.5 / 4.0
    ));
    // Before the last key the keys show.
    assert!(close(eval_on_opacity("loopOut()", 1.0).unwrap(), 0.5));
    // loopIn before the first key: there is none before 0 s here.
    assert!(close(eval_on_opacity("loopIn()", 1.0).unwrap(), 0.5));
}

#[test]
fn wiggle_random_and_noise_are_repeatable_and_bounded() {
    let mut seen = Vec::new();
    for i in 0..50 {
        let t = i as f64 * 0.1;
        let a = eval_on_opacity("wiggle(3, 0.2)", t).unwrap();
        let b = eval_on_opacity("wiggle(3, 0.2)", t).unwrap();
        assert_eq!(a.to_bits(), b.to_bits(), "wiggle must be repeatable");
        let keyed = (t / 2.0).min(1.0);
        assert!((a - keyed).abs() <= 0.2 + 1e-6 || a == 0.0 || a == 1.0);
        seen.push(a);
    }
    seen.dedup();
    assert!(seen.len() > 10, "wiggle must move");
    let r1 = eval_on_opacity("random()", 0.5).unwrap();
    let r2 = eval_on_opacity("random()", 1.5).unwrap();
    assert_eq!(
        r1.to_bits(),
        r2.to_bits(),
        "random() does not change with time"
    );
    let r3 = eval_on_opacity("seedRandom(7); random()", 0.5).unwrap();
    assert_ne!(r1.to_bits(), r3.to_bits());
    for i in 0..200 {
        let x = i as f64 * 0.37 - 30.0;
        for v in [
            noise::noise1(x, 3),
            noise::noise2(x, x * 0.5, 3),
            noise::noise3(x, -x, 1.0, 3),
        ] {
            assert!((-1.0..=1.0).contains(&v));
        }
        // Continuous.
        assert!((noise::noise1(x, 3) - noise::noise1(x + 1e-6, 3)).abs() < 1e-4);
    }
}

#[test]
fn mistakes_are_found_with_their_line_and_column() {
    let cases: &[(&str, u32, u32)] = &[
        ("1 +", 1, 4),
        ("\n  foo(1)", 2, 3),
        ("value +* 2", 1, 8),
        ("[1, 2, 3, 4, 5]", 1, 1),
        ("while (true) {}", 1, 1),
        ("let time = 3", 1, 1),
        ("layer(1 + time).position", 1, 6),
        ("\"name\" + 1", 1, 1),
        ("sin(1, 2)", 1, 1),
        ("(1", 1, 3),
        ("1 2", 1, 3),
        ("loopOut(\"spin\")", 1, 9),
        ("thisLayer.wobble", 1, 10),
        ("@", 1, 1),
        ("\"open", 1, 1),
        ("/* open", 1, 1),
        ("", 1, 1),
    ];
    for &(text, line, col) in cases {
        let e = check(text, Prop::Opacity).expect_err(text);
        assert_eq!((e.line, e.col), (line, col), "{text}: {e}");
        assert!(!e.msg.is_empty());
    }
}

#[test]
fn limits_stop_deep_long_and_huge_expressions() {
    let deep = "(".repeat(200) + "1" + &")".repeat(200);
    assert!(check(&deep, Prop::Opacity).is_err());
    let long = vec!["1"; 3000].join("+");
    assert!(check(&long, Prop::Opacity).is_err(), "tree too deep");
    let chain = "-".repeat(5000) + "1";
    assert!(check(&chain, Prop::Opacity).is_err());
    let huge = "1".repeat(20_000);
    assert!(check(&huge, Prop::Opacity).is_err());
    let calls = "sin(".repeat(100) + "1" + &")".repeat(100);
    assert!(check(&calls, Prop::Opacity).is_err());
    // Within the limits.
    let ok = vec!["1"; 150].join("+");
    assert!(check(&ok, Prop::Opacity).is_ok());
    // Things that cannot be written at all: loops and functions of one's own.
    for t in ["for (;;) {}", "function f() { f() }", "do {} while (1)"] {
        assert!(check(t, Prop::Opacity).is_err());
    }
    // Running mistakes keep the keyed value and are reported.
    let e = eval_on_opacity("1 / (time - time)", 1.0).unwrap_err();
    assert!(e.contains("division by zero"), "{e}");
    let e = eval_on_opacity("[1, 2][5]", 1.0).unwrap_err();
    assert!(e.contains("index"), "{e}");
    let e = eval_on_opacity("exp(1000)", 1.0).unwrap_err();
    assert!(e.contains("finite") || e.contains("large"), "{e}");
}

/// A small deterministic random source for the fuzz test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = noise::mix(self.0);
        self.0
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[(self.next() % xs.len() as u64) as usize]
    }
}

#[test]
fn random_token_soup_never_panics() {
    let parts = [
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        ",",
        ";",
        ".",
        "?",
        ":",
        "+",
        "-",
        "*",
        "/",
        "%",
        "**",
        "<",
        ">",
        "<=",
        "==",
        "!=",
        "&&",
        "||",
        "!",
        "=",
        "1",
        "0",
        "2.5",
        "1e308",
        "time",
        "value",
        "x",
        "let",
        "if",
        "else",
        "\n",
        "layer",
        "\"A\"",
        "\"B\"",
        "position",
        "wiggle",
        "loopOut",
        "\"cycle\"",
        "random",
        "sin",
        "valueAtTime",
        "thisLayer",
        "comp",
        "index",
        "key",
        "numKeys",
        "noise",
        "seedRandom",
        "linear",
        "ease",
        "rotate",
        "cross",
        "x",
        "y",
        "parent",
        "prop",
        "\"opacity\"",
        "return",
        "while",
        "@",
        "'",
        "\"",
    ];
    let mut rng = Rng(42);
    let (mut doc, a) = one_layer();
    let b = doc.add_layer(None, "B", LayerKind::Pixel).unwrap();
    let mut ok = 0;
    for _ in 0..20_000 {
        let n = 1 + (rng.next() % 24) as usize;
        let mut text = String::new();
        for _ in 0..n {
            text.push_str(rng.pick(&parts));
            if rng.next().is_multiple_of(2) {
                text.push(' ');
            }
        }
        if check(&text, Prop::Opacity).is_ok() {
            ok += 1;
            // Correct ones also run.
            let mut data = AnimData::default();
            data.set_expression(&doc, a, Prop::Opacity, Some(&text), sec(0.0));
            data.set_expression(&doc, b, Prop::Position, Some(&text), sec(0.0));
            doc.set_anim(Arc::new(data));
            let mut r = PoseReport::default();
            pose_into(&mut doc, sec(1.0), &mut r);
            let o = doc.layer(a).unwrap().opacity;
            assert!(o.is_finite() && (0.0..=1.0).contains(&o), "{text}");
        }
    }
    assert!(
        ok > 100,
        "the soup should hold some correct expressions ({ok})"
    );
}

fn two_layers() -> (Document, LayerId, LayerId, AnimData) {
    let mut doc = Document::new(800, 600, 72.0);
    let a = doc.add_layer(None, "Leader", LayerKind::Pixel).unwrap();
    let b = doc.add_layer(None, "Follower", LayerKind::Pixel).unwrap();
    let mut data = AnimData::default();
    data.set_xf_base(a, XfParts::default());
    let tr = data.track_mut(a, Prop::Position).unwrap();
    tr.put(Key::new(sec(0.0), [0.0; 4]), false);
    tr.put(Key::new(sec(2.0), [200.0, 100.0, 0.0, 0.0]), false);
    (doc, a, b, data)
}

fn position(doc: &Document, id: LayerId) -> [f64; 2] {
    let anchor = crate::anim::xform::default_anchor(doc, id);
    crate::anim::xform::current_parts(doc, id, anchor)
        .map(|p| p.position)
        .unwrap()
}

#[test]
fn one_layer_follows_another_through_a_property_link() {
    let (mut doc, a, b, mut data) = two_layers();
    assert!(data.set_expression(
        &doc,
        b,
        Prop::Position,
        Some("layer(\"Leader\").position + [10, 5]"),
        sec(0.0)
    ));
    doc.set_anim(Arc::new(data));
    let mut r = PoseReport::default();
    pose_into(&mut doc, sec(1.0), &mut r);
    let pa = position(&doc, a);
    let pb = position(&doc, b);
    assert!(close(pa[0], 100.0) && close(pa[1], 50.0), "{pa:?}");
    assert!(close(pb[0], 110.0) && close(pb[1], 55.0), "{pb:?}");
    // Renaming the leader breaks the link with a clear message; the document still poses.
    doc.layer_mut(a).unwrap().name = "Other".into();
    pose_into(&mut doc, sec(1.5), &mut r);
    let probs = r.expr.problems();
    assert_eq!(probs.len(), 1);
    assert_eq!(probs[0].kind, ProblemKind::Link);
    assert!(probs[0].error.msg.contains("Leader"));
    assert!(close(position(&doc, a)[0], 150.0));
}

#[test]
fn cycles_are_found_and_switched_off_while_the_rest_still_works() {
    let (mut doc, a, b, mut data) = two_layers();
    let c = doc.add_layer(None, "Third", LayerKind::Pixel).unwrap();
    data.set_expression(
        &doc,
        a,
        Prop::Position,
        Some("layer(\"Follower\").position"),
        sec(0.0),
    );
    data.set_expression(
        &doc,
        b,
        Prop::Position,
        Some("layer(\"Leader\").position"),
        sec(0.0),
    );
    data.set_expression(&doc, c, Prop::Rotation, Some("time * 90"), sec(0.0));
    // A layer reading itself through its own other property is fine (no cycle).
    data.set_expression(
        &doc,
        c,
        Prop::Scale,
        Some("[1, 1] + rotation / 900"),
        sec(0.0),
    );
    doc.set_anim(Arc::new(data));
    let probs = diagnose(&doc, sec(1.0));
    let cycles: Vec<_> = probs
        .iter()
        .filter(|p| p.kind == ProblemKind::Cycle)
        .collect();
    assert_eq!(cycles.len(), 2, "{probs:?}");
    assert!(cycles[0].error.msg.contains("cycle"));
    let mut r = PoseReport::default();
    pose_into(&mut doc, sec(1.0), &mut r);
    // The cycle shows the keyed value of the leader.
    assert!(close(position(&doc, a)[0], 100.0));
    let rot =
        crate::anim::xform::current_parts(&doc, c, crate::anim::xform::default_anchor(&doc, c))
            .unwrap();
    assert!(close(rot.rotation, 90.0), "{rot:?}");
    assert!(close(rot.scale[0], 1.1), "{rot:?}");
}

#[test]
fn values_do_not_depend_on_the_order_of_poses_or_on_the_cache() {
    let (mut doc, a, b, mut data) = two_layers();
    data.set_expression(
        &doc,
        b,
        Prop::Position,
        Some("layer(\"Leader\").position + wiggle(2, 30)"),
        sec(0.0),
    );
    data.set_expression(
        &doc,
        a,
        Prop::Rotation,
        Some("noise(time * 3) * 45"),
        sec(0.0),
    );
    data.set_expression(&doc, b, Prop::Opacity, Some("0.5"), sec(0.0));
    doc.set_anim(Arc::new(data));
    let times: Vec<f64> = (0..40).map(|i| i as f64 * 0.05).collect();
    let sample = |doc: &mut Document, r: &mut PoseReport, t: f64| {
        pose_into(doc, sec(t), r);
        (
            doc.layer(a).unwrap().transform,
            doc.layer(b).unwrap().transform,
            doc.layer(b).unwrap().opacity,
        )
    };
    let mut r = PoseReport::default();
    let forward: Vec<_> = times.iter().map(|&t| sample(&mut doc, &mut r, t)).collect();
    let mut back: Vec<_> = times
        .iter()
        .rev()
        .map(|&t| sample(&mut doc, &mut r, t))
        .collect();
    back.reverse();
    assert_eq!(forward, back);
    // A fresh report each time (no cache) gives the same.
    let fresh: Vec<_> = times
        .iter()
        .map(|&t| sample(&mut doc, &mut PoseReport::default(), t))
        .collect();
    assert_eq!(forward, fresh);
    // The still opacity expression is skipped after the first pose.
    let mut r = PoseReport::default();
    pose_into(&mut doc, sec(0.1), &mut r);
    let first = r.expr.evaluated;
    pose_into(&mut doc, sec(0.2), &mut r);
    assert_eq!(
        r.expr.evaluated,
        first - 1,
        "the still expression is taken from the memo"
    );
}

#[test]
fn switched_off_and_removed_expressions_show_the_keys_again() {
    let (mut doc, id) = one_layer();
    let mut data = AnimData::default();
    data.set_expression(&doc, id, Prop::Opacity, Some("0.25"), sec(0.0));
    doc.set_anim(Arc::new(data.clone()));
    let mut r = PoseReport::default();
    pose_into(&mut doc, sec(0.0), &mut r);
    assert!(close(doc.layer(id).unwrap().opacity as f64, 0.25));
    assert!(data.set_expression_on(id, Prop::Opacity, false));
    doc.set_anim(Arc::new(data.clone()));
    pose_into(&mut doc, sec(0.0), &mut r);
    assert!(close(doc.layer(id).unwrap().opacity as f64, 1.0));
    assert_eq!(data.expressions().count(), 1);
    data.set_expression(&doc, id, Prop::Opacity, None, sec(0.0));
    assert_eq!(data.expressions().count(), 0);
    // A transform expression on a layer that had no track needs no key.
    data.set_expression(&doc, id, Prop::Rotation, Some("45"), sec(0.0));
    assert!(data.track(id, Prop::Rotation).unwrap().keys.is_empty());
    doc.set_anim(Arc::new(data));
    pose_into(&mut doc, sec(0.0), &mut r);
    let p =
        crate::anim::xform::current_parts(&doc, id, crate::anim::xform::default_anchor(&doc, id))
            .unwrap();
    assert!(close(p.rotation, 45.0));
}

#[test]
fn the_pick_whip_writes_text_that_compiles() {
    for p in [
        Prop::Position,
        Prop::Opacity,
        Prop::Filter(2),
        Prop::TextSize,
    ] {
        let t = pick_whip_text("My \"odd\" layer", p);
        let info = check(&t, Prop::Rotation).unwrap_or_else(|e| panic!("{t}: {e}"));
        assert_eq!(info.layers, vec!["My \"odd\" layer".to_string()]);
    }
}

/// `cargo test --release -p nvp-core expr_cost -- --ignored --nocapture`
#[test]
#[ignore = "timing, run by hand"]
fn expr_cost() {
    // One expression, many times.
    let cases = [
        "value",
        "value + [10, 0]",
        "wiggle(2, 30)",
        "layer(\"l0\").position + [50, 0]",
        "let s = sin(time * 4) * 20; [value[0] + s, value[1] - s]",
        "loopOut(\"pingpong\")",
    ];
    for text in cases {
        let code = compile_text(text, Prop::Position).unwrap();
        let refs = vec![eval::V::of([1.0, 2.0, 0.0, 0.0], 2); code.refs.len()];
        let links: Vec<plan::Link> = code
            .refs
            .iter()
            .map(|r| plan::Link {
                layer: LayerId(1),
                prop: r.prop,
                dep: None,
                track: None,
            })
            .collect();
        let keys = [
            Key::new(sec(0.0), [0.0; 4]),
            Key::new(sec(1.0), [100.0, 0.0, 0.0, 0.0]),
        ];
        let places = vec![(1.0, 1.0); code.layers.len()];
        let n = 2_000_000;
        let t0 = std::time::Instant::now();
        let mut acc = 0.0;
        for i in 0..n {
            let env = eval::Env {
                t: i as f64 * 1e-4,
                fps: 30.0,
                duration: 5.0,
                comp: (1920.0, 1080.0),
                num_layers: 1.0,
                value: eval::V::of([3.0, 4.0, 0.0, 0.0], 2),
                dims: 2,
                keys: &keys,
                spatial: true,
                refs: &refs,
                links: &links,
                places: &places,
                seed: 7,
                world: None,
            };
            acc += eval::run(&code, &env).unwrap().v[0];
        }
        let ns = t0.elapsed().as_secs_f64() * 1e9 / n as f64;
        eprintln!("{text:60} {ns:7.1} ns per evaluation ({acc:.0})");
    }
    // Pose of 1000 layers: keys only, and with an expression on every position.
    for with in [false, true] {
        let mut doc = Document::new(1920, 1080, 72.0);
        let mut data = AnimData::default();
        let mut first = None;
        for i in 0..1000 {
            let id = doc
                .add_layer(None, format!("l{i}"), LayerKind::Pixel)
                .unwrap();
            first.get_or_insert(id);
            data.set_xf_base(id, XfParts::default());
            for (p, a, b) in [
                (
                    Prop::Position,
                    [0.0, i as f64, 0.0, 0.0],
                    [1900.0, 1000.0, 0.0, 0.0],
                ),
                (Prop::Rotation, [0.0; 4], [360.0, 0.0, 0.0, 0.0]),
                (Prop::Opacity, [0.0; 4], [1.0, 0.0, 0.0, 0.0]),
            ] {
                let tr = data.track_mut(id, p).unwrap();
                for (t, v) in [(sec(0.0), a), (sec(2.0), b), (sec(4.0), a)] {
                    let mut k = Key::new(t, v);
                    NamedEase::EasyEase.apply(&mut k);
                    tr.put(k, false);
                }
            }
            if with {
                let text = if i == 0 {
                    "value + wiggle(2, 10)".to_string()
                } else {
                    format!("layer(\"l{}\").position + [2, 0]", i - 1)
                };
                data.set_expression(&doc, id, Prop::Position, Some(&text), sec(0.0));
            }
        }
        doc.set_anim(Arc::new(data));
        let fps = doc.anim().setup.fps;
        let mut r = PoseReport::default();
        let t0 = std::time::Instant::now();
        pose_into(&mut doc, sec(0.1), &mut r);
        let plan_ms = t0.elapsed().as_secs_f64() * 1e3;
        let frames = 150;
        let t0 = std::time::Instant::now();
        let mut worst = 0.0f64;
        for f in 0..frames {
            let t1 = std::time::Instant::now();
            pose_into(&mut doc, fps.frame_time(f), &mut r);
            worst = worst.max(t1.elapsed().as_secs_f64());
        }
        let mean = t0.elapsed().as_secs_f64() * 1e3 / frames as f64;
        eprintln!(
            "pose 1000 layers x 3 tracks, expressions {}: first pose (plan) {plan_ms:.3} ms, mean {mean:.3} ms, worst {:.3} ms",
            if with { 1000 } else { 0 },
            worst * 1e3
        );
        let _ = first;
    }
    let _: Value = [0.0; 4];
}

/// Where a layer's own (0, 0) lands in its parent (its position with anchor 0, no turn).
fn origin(doc: &Document, id: LayerId) -> (f64, f64) {
    let (x, y) = doc.layer(id).unwrap().transform.apply((0.0, 0.0));
    (x as f64, y as f64)
}

/// A layer standing still whose position only an expression moves, with motion blur on.
fn wiggling(text: &str) -> (Document, LayerId) {
    let mut doc = Document::new(400, 200, 72.0);
    let id = doc.add_layer(None, "w", LayerKind::Pixel).unwrap();
    doc.pixels_mut(id)
        .unwrap()
        .fill_rect(0, 0, 20, 20, [255, 255, 255, 255]);
    let mut data = AnimData::default();
    data.setup.motion_blur = crate::space3d::MotionBlur {
        on: true,
        angle: 360.0,
        phase: -180.0,
        samples: 16,
    };
    data.set_xf_base(
        id,
        XfParts {
            position: [190.0, 90.0],
            ..Default::default()
        },
    );
    assert!(data.set_expression(&doc, id, Prop::Position, Some(text), sec(0.0)));
    doc.set_anim(Arc::new(data));
    doc.set_space(
        id,
        Some(crate::space3d::LayerSpace {
            motion_blur: true,
            ..Default::default()
        }),
    );
    (doc, id)
}

#[test]
fn a_wiggling_layer_blurs_along_the_path_its_expression_makes() {
    let (mut doc, id) = wiggling("wiggle(8, 30)");
    let t = sec(1.0);
    crate::anim::pose(&mut doc, t);
    let subs = doc.space(id).unwrap().subs.clone();
    assert_eq!(subs.len(), 16);
    // Every sub-frame is where the expression puts the layer at that moment: the same as a
    // pose (without blur) at the sub-frame's time.
    let frame = doc.anim().setup.fps.frame_len() as f64;
    let offs: Vec<f64> = doc.anim().setup.motion_blur.offsets().collect();
    let mut places = Vec::new();
    for (k, off) in offs.iter().enumerate() {
        let tk = Time(t.0 + (off * frame).round() as i64);
        let mut one = doc.clone();
        crate::anim::pose(&mut one, tk);
        let want = one.layer(id).unwrap().transform;
        assert_eq!(subs[k].transform, want, "sub-frame {k}");
        places.push(origin(&one, id));
    }
    // The wiggle really moves within the frame, so the layer is drawn blurred along it.
    let spread = places
        .iter()
        .map(|p| (p.0 - places[0].0).hypot(p.1 - places[0].1))
        .fold(0.0f64, f64::max);
    assert!(spread > 1.0, "the sub-frames move ({spread})");
    let r = doc.for_render();
    let shown = r.shown_space(id).expect("blurred");
    assert!(shown.maps.len() >= 2, "{}", shown.maps.len());
    // Posing again writes nothing (the sub-frames are the same every time).
    assert_eq!(crate::anim::pose(&mut doc, t).writes, 0);
}

#[test]
fn a_layer_that_shakes_and_comes_back_within_a_frame_still_gets_samples() {
    // Out and back within the shutter: first and last sub-frame meet, the path between does
    // not.
    let (mut doc, id) = wiggling("value + [sin(time * 2 * PI * 30) * 40, 0]");
    crate::anim::pose(&mut doc, sec(1.0));
    let r = doc.for_render();
    let n = r.shown_space(id).map_or(0, |s| s.maps.len());
    assert!(n >= 8, "samples along the shaking path: {n}");
}

/// A symbol "Clip" whose master holds "Dot" (opacity and position keyed, opacity by an
/// expression of time) and "Follow" (position following "Dot" by an expression), placed
/// `n` times; also a comp layer called "Dot" that the master's expressions must not read.
fn clip_scene(n: usize) -> (Document, Vec<LayerId>, LayerId) {
    use crate::history::Command;
    let mut doc = Document::new(800, 600, 72.0);
    let dot = doc.add_layer(None, "Dot", LayerKind::Pixel).unwrap();
    let follow = doc.add_layer(None, "Follow", LayerKind::Pixel).unwrap();
    let mut mk = crate::symbol_commands::MakeSymbol::new(vec![dot, follow], "Clip");
    mk.apply(&mut doc).unwrap();
    let (sym, first) = mk.result().unwrap();
    let mut inst = vec![first];
    for _ in 1..n {
        let mut p =
            crate::symbol_commands::PlaceInstance::new(sym, crate::transform::Transform::IDENTITY);
        p.apply(&mut doc).unwrap();
        inst.push(p.instance().unwrap());
    }
    // The comp's own "Dot", on top of everything.
    let decoy = doc.add_layer(None, "Dot", LayerKind::Pixel).unwrap();
    let mut data = (*doc.anim_arc()).clone();
    for id in [dot, follow, decoy] {
        data.set_xf_base(id, XfParts::default());
    }
    data.set_xf_base(
        decoy,
        XfParts {
            position: [1000.0, 1000.0],
            ..Default::default()
        },
    );
    let tr = data.track_mut(dot, Prop::Position).unwrap();
    tr.put(Key::new(sec(0.0), [0.0; 4]), false);
    tr.put(Key::new(sec(4.0), [400.0, 0.0, 0.0, 0.0]), false);
    assert!(data.set_expression(&doc, dot, Prop::Opacity, Some("time / 4"), sec(0.0)));
    assert!(data.set_expression(
        &doc,
        follow,
        Prop::Position,
        Some("layer(\"Dot\").position + [10, 0]"),
        sec(0.0)
    ));
    doc.set_anim(Arc::new(data));
    (doc, inst, decoy)
}

#[test]
fn precomp_instances_run_their_expressions_on_their_own_clocks() {
    let (mut doc, inst, _) = clip_scene(2);
    let mut data = (*doc.anim_arc()).clone();
    data.set_time_map(
        inst[1],
        Some(crate::anim::TimeMap {
            offset: sec(2.0),
            ..Default::default()
        }),
    );
    doc.set_anim(Arc::new(data));
    let mut r = PoseReport::default();
    pose_into(&mut doc, sec(3.0), &mut r);
    assert!(r.expr.problems().is_empty(), "{:?}", r.expr.problems());
    let kid = |doc: &Document, g: LayerId, k: usize| doc.layer(g).unwrap().children[k];
    // Instance 0 plays at 3 s, instance 1 at 1 s; "Dot" inside resolves to the copy in the
    // same instance, not to the comp's "Dot".
    for (g, local) in [(inst[0], 3.0), (inst[1], 1.0)] {
        let (d, f) = (kid(&doc, g, 0), kid(&doc, g, 1));
        let op = doc.layer(d).unwrap().opacity as f64;
        assert!(close(op, local / 4.0), "opacity at {local}: {op}");
        let (x, y) = origin(&doc, f);
        assert!(
            close(x, local * 100.0 + 10.0) && close(y, 0.0),
            "follow at {local}: {x}, {y}"
        );
    }
    // Poses in any order give the same (contexts do not leak between instances).
    let a = (
        doc.layer(kid(&doc, inst[1], 1)).unwrap().transform,
        doc.layer(kid(&doc, inst[0], 0)).unwrap().opacity,
    );
    pose_into(&mut doc, sec(0.5), &mut r);
    pose_into(&mut doc, sec(3.0), &mut PoseReport::default());
    let b = (
        doc.layer(kid(&doc, inst[1], 1)).unwrap().transform,
        doc.layer(kid(&doc, inst[0], 0)).unwrap().opacity,
    );
    assert_eq!(a, b);
}

#[test]
fn a_precomp_inside_a_precomp_runs_its_expressions_with_both_clocks() {
    use crate::history::Command;
    let (mut doc, inst, _) = clip_scene(1);
    let mut mk = crate::symbol_commands::MakeSymbol::new(vec![inst[0]], "Outer");
    mk.apply(&mut doc).unwrap();
    let (outer_sym, outer) = mk.result().unwrap();
    let mut p = crate::symbol_commands::PlaceInstance::new(
        outer_sym,
        crate::transform::Transform::IDENTITY,
    );
    p.apply(&mut doc).unwrap();
    let outer2 = p.instance().unwrap();
    let mut data = (*doc.anim_arc()).clone();
    data.set_time_map(
        outer2,
        Some(crate::anim::TimeMap {
            speed: 0.5,
            ..Default::default()
        }),
    );
    doc.set_anim(Arc::new(data));
    let mut r = PoseReport::default();
    pose_into(&mut doc, sec(2.0), &mut r);
    let kid = |doc: &Document, g: LayerId, k: usize| doc.layer(g).unwrap().children[k];
    for (o, local) in [(outer, 2.0), (outer2, 1.0)] {
        let clip = kid(&doc, o, 0);
        let op = doc.layer(kid(&doc, clip, 0)).unwrap().opacity as f64;
        assert!(close(op, local / 4.0), "opacity at {local}: {op}");
        let (x, _) = origin(&doc, kid(&doc, clip, 1));
        assert!(close(x, local * 100.0 + 10.0), "follow at {local}: {x}");
    }
}

#[test]
fn value_at_time_and_keys_of_another_layer_go_through_its_expression() {
    let (mut doc, a, b, mut data) = two_layers();
    // The leader is moved by an expression only (its keys are replaced by it).
    data.remove_track(a, Prop::Position);
    data.set_expression(&doc, a, Prop::Position, Some("[time * 100, 0]"), sec(0.0));
    data.set_expression(
        &doc,
        b,
        Prop::Position,
        Some("layer(\"Leader\").position.valueAtTime(time - 0.5) + [0, 10]"),
        sec(0.0),
    );
    let tr = data.track_mut(a, Prop::Opacity).unwrap();
    tr.put(Key::new(sec(0.0), [0.0; 4]), false);
    tr.put(Key::new(sec(2.0), [1.0, 0.0, 0.0, 0.0]), false);
    data.set_expression(&doc, a, Prop::Opacity, Some("value * 0.5"), sec(0.0));
    data.set_expression(
        &doc,
        b,
        Prop::Opacity,
        Some("layer(\"Leader\").opacity.key(2)"),
        sec(0.0),
    );
    doc.set_anim(Arc::new(data));
    let mut r = PoseReport::default();
    pose_into(&mut doc, sec(1.0), &mut r);
    assert!(r.expr.problems().is_empty(), "{:?}", r.expr.problems());
    let (x, y) = origin(&doc, b);
    assert!(close(x, 50.0) && close(y, 10.0), "{x}, {y}");
    assert!(close(doc.layer(b).unwrap().opacity as f64, 0.5));
}

#[test]
fn value_at_time_follows_chains_of_expressions_and_stops_at_its_depth() {
    let mut doc = Document::new(800, 600, 72.0);
    let mut data = AnimData::default();
    let mut ids = Vec::new();
    for i in 0..8 {
        let id = doc
            .add_layer(None, format!("c{i}"), LayerKind::Pixel)
            .unwrap();
        data.set_xf_base(id, XfParts::default());
        let text = if i == 0 {
            "[time * 100, 0]".to_string()
        } else {
            format!(
                "layer(\"c{}\").position.valueAtTime(time - 0.1) + [1, 0]",
                i - 1
            )
        };
        assert!(data.set_expression(&doc, id, Prop::Position, Some(&text), sec(0.0)));
        ids.push(id);
    }
    doc.set_anim(Arc::new(data));
    let mut r = PoseReport::default();
    pose_into(&mut doc, sec(1.0), &mut r);
    assert!(r.expr.problems().is_empty(), "{:?}", r.expr.problems());
    // Within the nesting depth each step looks a tenth of a second back along the chain.
    for (i, &id) in ids.iter().enumerate().take(3) {
        let (x, _) = origin(&doc, id);
        let want = 100.0 - 10.0 * i as f64 + i as f64;
        assert!(close(x, want), "c{i}: {x} != {want}");
    }
    // Deeper ones still give a finite value, and nothing hangs.
    for &id in &ids {
        let (x, y) = origin(&doc, id);
        assert!(x.is_finite() && y.is_finite());
    }
}

#[test]
fn the_curve_of_an_expression_is_what_the_pose_shows() {
    let (mut doc, a, b, mut data) = two_layers();
    data.set_expression(
        &doc,
        b,
        Prop::Position,
        Some("layer(\"Leader\").position + wiggle(3, 25)"),
        sec(0.0),
    );
    doc.set_anim(Arc::new(data));
    let anim = doc.anim_arc();
    let curve = anim
        .expr_curve(&doc, b, Prop::Position, 0.0, 2.0, 41)
        .expect("a curve");
    assert_eq!(curve.len(), 41);
    for &(s, v) in curve.iter() {
        let mut r = PoseReport::default();
        let mut one = doc.clone();
        pose_into(&mut one, sec(s), &mut r);
        assert_eq!(r.expr.value_of(b, Prop::Position), Some(v), "at {s}");
    }
    // Kept: asking again costs nothing and gives the same samples.
    let again = anim
        .expr_curve(&doc, b, Prop::Position, 0.0, 2.0, 41)
        .unwrap();
    assert!(Arc::ptr_eq(&curve, &again));
    // A property without an expression has no curve.
    assert!(
        anim.expr_curve(&doc, a, Prop::Position, 0.0, 2.0, 41)
            .is_none()
    );
}

/// A document of `n` layers whose position is keyed across the canvas, with an expression on
/// every position (`with`), motion blur of 16 samples on every layer (`blur`).
fn blur_scene(n: usize, with: bool, blur: bool) -> Document {
    let mut doc = Document::new(1920, 1080, 72.0);
    let mut data = AnimData::default();
    data.setup.motion_blur = crate::space3d::MotionBlur {
        on: blur,
        samples: 16,
        ..Default::default()
    };
    let mut ids = Vec::new();
    for i in 0..n {
        let id = doc
            .add_layer(None, format!("l{i}"), LayerKind::Pixel)
            .unwrap();
        ids.push(id);
        data.set_xf_base(id, XfParts::default());
        let tr = data.track_mut(id, Prop::Position).unwrap();
        for (t, v) in [
            (sec(0.0), [0.0, i as f64, 0.0, 0.0]),
            (sec(4.0), [1900.0, 1000.0, 0.0, 0.0]),
        ] {
            let mut k = Key::new(t, v);
            NamedEase::EasyEase.apply(&mut k);
            tr.put(k, false);
        }
        if with {
            data.set_expression(
                &doc,
                id,
                Prop::Position,
                Some("value + wiggle(3, 20)"),
                sec(0.0),
            );
        }
    }
    doc.set_anim(Arc::new(data));
    for id in ids {
        doc.set_space(
            id,
            Some(crate::space3d::LayerSpace {
                motion_blur: true,
                ..Default::default()
            }),
        );
    }
    doc
}

/// Pose cost of 1000 layers with motion blur of 16 samples, with and without an expression on
/// every position: `cargo test --release -p nvp-core expr_blur_cost -- --ignored --nocapture`.
#[test]
#[ignore = "timing, run by hand"]
fn expr_blur_cost() {
    for (with, blur) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut doc = blur_scene(1000, with, blur);
        let fps = doc.anim().setup.fps;
        let mut r = PoseReport::default();
        pose_into(&mut doc, sec(0.05), &mut r);
        let frames = 120;
        let t0 = std::time::Instant::now();
        let mut worst = 0.0f64;
        for f in 0..frames {
            let t1 = std::time::Instant::now();
            pose_into(&mut doc, fps.frame_time(f), &mut r);
            worst = worst.max(t1.elapsed().as_secs_f64());
        }
        let mean = t0.elapsed().as_secs_f64() * 1e3 / frames as f64;
        eprintln!(
            "pose 1000 layers, expressions {with}, motion blur 16 {blur}: mean {mean:.3} ms, worst {:.3} ms",
            worst * 1e3
        );
    }
}
