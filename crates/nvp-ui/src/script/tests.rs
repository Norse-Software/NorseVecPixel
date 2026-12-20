//! The script language on its own, against a stand-in for the registry.

use std::time::Duration;

use serde_json::{Value, json};

use super::*;

/// Answers every call with its arguments (and `{"n": count}`); `fail_on` fails.
#[derive(Default)]
struct Fake {
    calls: Vec<(String, Value)>,
    printed: Vec<String>,
    fail_on: Option<&'static str>,
}

impl Host for Fake {
    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.calls.push((name.to_string(), args.clone()));
        if self.fail_on == Some(name) {
            return Err("no such layer".into());
        }
        Ok(json!({"n": self.calls.len(), "args": args}))
    }

    fn print(&mut self, line: &str) {
        self.printed.push(line.to_string());
    }
}

fn run(v: Value) -> (Outcome, Fake, Run) {
    run_with(v, Limits::default())
}

fn run_with(v: Value, limits: Limits) -> (Outcome, Fake, Run) {
    let script = Script::from_value(&v).expect("script reads");
    let mut fake = Fake::default();
    let (outcome, run) = run_to_end(&script, limits, &mut fake);
    (outcome, fake, run)
}

fn eval_str(src: &str) -> Result<Value, String> {
    let e = expr::parse(src)?;
    let vars = Vars::default();
    let mut b = expr::Budget {
        used: 0,
        limit: 1_000_000,
    };
    expr::eval(&e, &vars, &mut b)
}

#[test]
fn expressions_follow_the_usual_rules() {
    for (src, want) in [
        ("1 + 2 * 3", json!(7)),
        ("(1 + 2) * 3", json!(9)),
        ("7 % 3", json!(1)),
        ("10 / 4", json!(2.5)),
        ("-2 * -3", json!(6)),
        ("'a' + 1", json!("a1")),
        ("'Star ' + (2 + 1)", json!("Star 3")),
        ("1 < 2 && 2 < 3", json!(true)),
        ("1 > 2 || 'x'", json!("x")),
        ("not true", json!(false)),
        ("!0", json!(true)),
        ("1 == 1.0", json!(true)),
        ("[1, 2] == [1, 2]", json!(true)),
        ("'b' > 'a'", json!(true)),
        ("[1, 2, 3][1]", json!(2)),
        ("[1, 2, 3][-1]", json!(3)),
        ("len('abc') + len([1, 2])", json!(5)),
        ("round(2.345, 2)", json!(2.35)),
        ("max(3, 9, 4)", json!(9)),
        ("min([3, 9, 4])", json!(3)),
        ("range(3)", json!([0, 1, 2])),
        ("range(1, 7, 2)", json!([1, 3, 5])),
        ("join(['a', 'b'], '-')", json!("a-b")),
        ("split('a,b', ',')", json!(["a", "b"])),
        ("append([1], 2)", json!([1, 2])),
        ("contains([1, 2], 2)", json!(true)),
        ("hex(255, 0, 16)", json!("#ff0010")),
        ("int(-2.7)", json!(-2)),
        ("num('2.5') * 2", json!(5)),
        ("str(3) + 'x'", json!("3x")),
        ("get(null, 'a', 5)", json!(5)),
        ("upper('ab')", json!("AB")),
        ("floor(pi())", json!(3)),
    ] {
        assert_eq!(eval_str(src).unwrap(), want, "{src}");
    }
    assert!(eval_str("rand(4)").unwrap().as_f64().unwrap() < 1.0);
    assert_eq!(
        eval_str("rand(4, 1)"),
        eval_str("rand(4, 1)"),
        "deterministic"
    );
    assert_ne!(eval_str("rand(4, 1)"), eval_str("rand(4, 2)"));
}

#[test]
fn bad_expressions_are_refused_with_a_reason() {
    for (src, why) in [
        ("1 +", "early"),
        ("1 2", "more after"),
        ("nope(1)", "no function"),
        ("len()", "takes"),
        ("'open", "not closed"),
        ("1 / 0", "division by zero"),
        ("[1][5]", "outside the list"),
        ("x", "no variable"),
        ("true + 1", "cannot be added"),
        ("sqrt(-1)", "negative"),
        ("range(1e9)", "more than"),
        ("1e400", "too big"),
        ("@", "cannot be used"),
    ] {
        let e = eval_str(src).expect_err(src);
        assert!(e.contains(why), "{src}: {e}");
    }
    // Deep nesting is refused when read, never a stack overflow.
    let deep = format!("{}1{}", "(".repeat(5000), ")".repeat(5000));
    assert!(expr::parse(&deep).is_err());
    let deep = format!("{}1{}", "(".repeat(200), ")".repeat(200));
    assert!(expr::parse(&deep).unwrap_err().contains("nests"));
    let minus = format!("{}1", "-".repeat(500));
    assert!(expr::parse(&minus).unwrap_err().contains("nests"));
    let dots = format!("a{}", ".b".repeat(100));
    assert!(expr::parse(&dots).is_err());
}

#[test]
fn templates_put_values_into_arguments() {
    let (outcome, fake, _) = run(json!([
        {"let": {"i": 2, "name": "Star"}},
        {"name": "shape_add", "args": {
            "name": "${name} ${i + 1}", "x": "=i * 10", "literal": "==not an expression",
            "dollar": "costs $5 and $${i}", "rect": ["=i", 0, 10, 10], "fill": "=hex(i, 0, 0)"}}
    ]));
    assert_eq!(outcome, Outcome::Done);
    let args = &fake.calls[0].1;
    assert_eq!(args["name"], "Star 3");
    assert_eq!(args["x"], 20, "whole numbers stay whole");
    assert_eq!(args["literal"], "=not an expression");
    assert_eq!(args["dollar"], "costs $5 and ${i}");
    assert_eq!(args["rect"], json!([2, 0, 10, 10]));
    assert_eq!(args["fill"], "#020000");
}

#[test]
fn loops_conditions_and_results_of_calls() {
    let (outcome, fake, run) = run(json!({
        "name": "demo",
        "vars": {"total": 0, "obj": {"a": 1, "b": 2}},
        "script": [
            {"for": "i", "from": 1, "to": 5, "do": [
                {"if": "i % 2 == 0", "then": [{"continue": true}]},
                {"name": "layer_add", "args": {"n": "=i"}, "as": "r"},
                {"let": {"total": "=total + r.n"}}
            ]},
            {"for": "x", "in": "[10, 20, 30]", "do": [
                {"if": "x == 30", "then": [{"break": true}]},
                {"print": "x is ${x}"}
            ]},
            {"let": {"n": 0}},
            {"while": "n < 3", "do": [{"let": {"n": "=n + 1"}}]},
            {"for": "d", "from": 3, "to": 1, "step": -1, "do": [{"print": "=d"}]},
            {"for": "k", "in": "obj", "do": [{"print": "=k + '=' + obj[k]"}]}
        ]
    }));
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(fake.calls.len(), 3, "odd i only");
    assert_eq!(
        run.var("total"),
        Some(&json!(6)),
        "1 + 2 + 3 (the call counts)"
    );
    assert_eq!(
        fake.printed,
        vec!["x is 10", "x is 20", "3", "2", "1", "a=1", "b=2"]
    );
    assert_eq!(run.var("n"), Some(&json!(3)));
    assert_eq!(run.name, "demo");
}

#[test]
fn a_failing_call_stops_the_script_unless_tried_or_kept_going() {
    let script = Script::from_value(&json!([
        {"name": "a"},
        {"name": "bad", "as": "r", "try": true},
        {"print": "=r.error"},
        {"name": "bad"},
        {"name": "never"}
    ]))
    .unwrap();
    let mut fake = Fake {
        fail_on: Some("bad"),
        ..Fake::default()
    };
    let (outcome, run) = run_to_end(&script, Limits::default(), &mut fake);
    assert_eq!(fake.printed, vec!["no such layer"]);
    assert!(run.failed_by_call);
    match outcome {
        Outcome::Failed(e) => assert!(e.starts_with("statement 4: bad:"), "{e}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(fake.calls.len(), 3);
    // Kept going: every call runs, the outcome counts the failures.
    let mut fake = Fake {
        fail_on: Some("bad"),
        ..Fake::default()
    };
    let mut run = Run::new(&script, Limits::default());
    run.keep_going = true;
    let outcome = run.resume(&mut fake, None).cloned().unwrap();
    assert_eq!(fake.calls.len(), 4);
    assert_eq!(outcome, Outcome::Failed("1 command(s) failed".into()));
}

#[test]
fn scripts_that_are_not_right_are_refused_before_they_run() {
    for (v, why) in [
        (json!({"name": "x"}), "a script is"),
        (json!([1]), "JSON object"),
        (json!([{}]), "needs one of"),
        (json!([{"name": "a", "for": "i"}]), "cannot be"),
        (json!([{"name": "a", "argz": {}}]), "does not belong"),
        (json!([{"name": "a", "args": [1]}]), "must be an object"),
        (json!([{"let": {"a b": 1}}]), "not a variable"),
        (json!([{"let": {"true": 1}}]), "not a variable"),
        (json!([{"for": "i", "from": 1}]), "needs"),
        (
            json!([{"for": "i", "in": "[]", "from": 1, "do": []}]),
            "not both",
        ),
        (json!([{"if": "1 +"}]), "statement 1"),
        (json!([{"continue": true}]), "inside a loop"),
        (json!([{"name": "a", "args": {"x": "=)"}}]), "cannot start"),
        (json!([{"print": "${x"}]), "not closed"),
        (json!({"script": [], "extra": 1}), "does not belong"),
    ] {
        let e = Script::from_value(&v).expect_err(&v.to_string());
        assert!(e.contains(why), "{v}: {e}");
    }
    // Too deep and too many.
    let mut deep = json!([]);
    for _ in 0..40 {
        deep = json!([{"if": "true", "then": deep}]);
    }
    assert!(Script::from_value(&deep).unwrap_err().contains("deep"));
    let many = Value::Array(vec![json!({"print": 1}); MAX_STATEMENTS + 1]);
    assert!(Script::from_value(&many).unwrap_err().contains("at most"));
    assert!(Script::parse(&"x".repeat(MAX_SCRIPT_BYTES + 1)).is_err());
    assert!(Script::parse("not json").unwrap_err().contains("JSON"));
    // Command names are checked against a list on request.
    let s = Script::from_value(
        &json!([{"name": "known"}, {"if": true, "then": [{"name": "unknown"}]}]),
    )
    .unwrap();
    assert_eq!(s.commands(), vec!["known", "unknown"]);
    assert!(
        s.check_commands(|c| c == "known")
            .unwrap_err()
            .contains("unknown")
    );
}

#[test]
fn hostile_scripts_stop_at_their_limits() {
    let small = Limits {
        steps: 50_000,
        calls: 100,
        time: Duration::from_secs(5),
        memory: 1024 * 1024,
    };
    // An endless loop ends at the step limit.
    let (o, _, _) = run_with(json!([{"while": true, "do": [{"let": {"x": 1}}]}]), small);
    assert!(
        matches!(&o, Outcome::Failed(e) if e.contains("steps")),
        "{o:?}"
    );
    // An endless loop of calls ends at the call limit.
    let (o, f, _) = run_with(json!([{"while": true, "do": [{"name": "x"}]}]), small);
    assert!(
        matches!(&o, Outcome::Failed(e) if e.contains("command calls")),
        "{o:?}"
    );
    assert_eq!(f.calls.len(), 100);
    // A text that doubles every turn hits the text or memory limit.
    let (o, _, _) = run_with(
        json!([{"let": {"s": "x"}}, {"while": true, "do": [{"let": {"s": "=s + s"}}]}]),
        Limits {
            steps: u64::MAX,
            ..small
        },
    );
    assert!(
        matches!(&o, Outcome::Failed(e) if e.contains("MB") || e.contains("bytes")),
        "{o:?}"
    );
    // A list that grows every turn hits the memory limit.
    let (o, _, _) = run_with(
        json!([{"let": {"l": "=range(1000)"}}, {"while": true, "do": [{"let": {"l": "=l + l"}}]}]),
        Limits {
            steps: u64::MAX,
            ..small
        },
    );
    assert!(matches!(&o, Outcome::Failed(_)), "{o:?}");
    // Nesting a value in itself is refused before it can blow the stack.
    let (o, _, _) = run_with(
        json!([{"let": {"v": 1}}, {"while": true, "do": [{"let": {"v": "=[v]"}}]}]),
        Limits {
            steps: u64::MAX,
            ..small
        },
    );
    assert!(
        matches!(&o, Outcome::Failed(e) if e.contains("nests")),
        "{o:?}"
    );
    // Time: a slow loop is stopped by the clock.
    let (o, _, _) = run_with(
        json!([{"while": true, "do": [{"let": {"x": "=range(1000)"}}]}]),
        Limits {
            steps: u64::MAX,
            time: Duration::from_millis(200),
            ..small
        },
    );
    assert!(
        matches!(&o, Outcome::Failed(e) if e.contains("ran for")),
        "{o:?}"
    );
    // Too many variables.
    let mut stmts = Vec::new();
    for i in 0..=MAX_VARS {
        stmts.push(json!({"let": {format!("v{i}"): i}}));
    }
    let (o, _, _) = run(Value::Array(stmts));
    assert!(
        matches!(&o, Outcome::Failed(e) if e.contains("variables")),
        "{o:?}"
    );
}

#[test]
fn a_run_can_be_resumed_in_slices_and_stopped_between_steps() {
    let script = Script::from_value(&json!([
        {"for": "i", "from": 1, "to": 300_000, "do": [{"let": {"x": "=i"}}]}
    ]))
    .unwrap();
    let mut fake = Fake::default();
    let mut run = Run::new(&script, Limits::default());
    let mut slices = 0;
    while run
        .resume(&mut fake, Some(Duration::from_millis(1)))
        .is_none()
    {
        slices += 1;
        assert!(slices < 100_000);
    }
    assert!(slices > 1, "it took more than one slice");
    assert_eq!(run.outcome(), Some(&Outcome::Done));
    assert_eq!(run.var("x"), Some(&json!(300_000)));
    // Stopped from outside.
    let mut run = Run::new(&script, Limits::default());
    assert!(
        run.resume(&mut fake, Some(Duration::from_millis(1)))
            .is_none()
    );
    run.stopper()
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(run.resume(&mut fake, None), Some(&Outcome::Stopped));
}

#[test]
fn the_same_script_always_does_the_same() {
    let v = json!([
        {"let": {"out": []}},
        {"for": "i", "from": 0, "to": 50, "do": [
            {"let": {"out": "=append(out, round(rand(7, i) * 1000))"}}
        ]}
    ]);
    let (_, _, a) = run(v.clone());
    let (_, _, b) = run(v);
    assert_eq!(a.var("out"), b.var("out"));
}
