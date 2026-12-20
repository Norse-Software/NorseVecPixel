//! The status bar's message goes away by itself.
//!
//! Code everywhere just sets `Ui::message`; the status bar notes when a message first shows
//! (`Shown`) and clears it once it has been up for `SHOW_FOR` seconds, or `SHOW_PROBLEM_FOR` for a
//! message that reports a problem, so that an old message never reads as if it were about what
//! the person does now. A message set again (a new string, even with the same words) starts its
//! time again. Only the drawn status bar lets messages expire, so code and tests that read
//! `Ui::message` right after an action see it as before.
//!
//! A problem or a hint about what the tool in use cannot do ("The layer is locked", "... is
//! hidden", "Select a layer first") is about that tool: it goes as soon as another tool is
//! chosen. Messages about something that was done ("Opened ...", "Saved") keep their time.

use crate::app::Ui;

/// How long an ordinary message stays, in seconds.
pub const SHOW_FOR: f64 = 8.0;
/// How long a message about a problem stays, in seconds.
pub const SHOW_PROBLEM_FOR: f64 = 20.0;

/// The message the status bar shows: which string (its address and length) and since when.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    ptr: usize,
    len: usize,
    since: f64,
    /// The tool in use when the message first showed.
    tool: crate::persona::Tool,
}

/// Does the message report a problem (and so deserve more time to be read)?
pub fn is_problem(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "fail",
        "error",
        "cannot",
        "can't",
        "could not",
        "couldn't",
        "refused",
        "not allowed",
        "invalid",
        "too large",
        "too big",
        "missing",
        "unable",
        "stopped",
    ]
    .iter()
    .any(|w| t.contains(w))
}

/// Is the message a problem or hint about what the tool in use cannot do (and so stale once
/// another tool is chosen)?
pub fn is_about_the_tool(text: &str) -> bool {
    let t = text.to_lowercase();
    is_problem(text)
        || [
            "locked",
            "hidden",
            "unlock",
            "first",
            "select a",
            "select one",
            "select the",
            "select some",
            "nothing to",
            "no layer",
            "not a ",
            "needs ",
            "only on",
            "only for",
            "choose a",
            "pick a",
            "painting on",
            "click ",
            "drag ",
            "press ",
            "hold ",
        ]
        .iter()
        .any(|w| t.contains(w))
}

/// Notes a new message and clears one that has been up long enough, at time `now` (seconds,
/// the window's clock). Returns how long the shown message still has, so the caller can ask
/// for a redraw then.
pub fn expire(app: &mut Ui, now: f64) -> Option<f64> {
    let Some(text) = app.message.as_ref() else {
        app.message_since = None;
        return None;
    };
    let (ptr, len) = (text.as_ptr() as usize, text.len());
    let tool = app.tool;
    let since = match app.message_since {
        Some(s) if s.ptr == ptr && s.len == len && s.since <= now => {
            if s.tool != tool && is_about_the_tool(text) {
                // Said about the tool before: another tool is in use now.
                app.message = None;
                app.message_since = None;
                return None;
            }
            s.since
        }
        _ => {
            app.message_since = Some(Shown {
                ptr,
                len,
                since: now,
                tool,
            });
            now
        }
    };
    let keep = if is_problem(text) {
        SHOW_PROBLEM_FOR
    } else {
        SHOW_FOR
    };
    let left = since + keep - now;
    if left <= 0.0 {
        app.message = None;
        app.message_since = None;
        return None;
    }
    Some(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The status bar's text after one frame at time `t`.
    fn frame(ctx: &egui::Context, app: &mut Ui, t: f64) -> String {
        let raw = egui::RawInput {
            time: Some(t),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 40.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| crate::menus::status_bar(ui, app));
        out.textures_delta.clear();
        fn walk(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => {
                    out.push_str(t.galley.text());
                    out.push('\n');
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut text = String::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut text));
        text
    }

    #[test]
    fn a_message_goes_away_after_a_while_and_a_new_one_starts_again() {
        let ctx = egui::Context::default();
        let mut app = Ui::new();
        app.message = Some("Opened picture.png".into());
        assert!(frame(&ctx, &mut app, 100.0).contains("Opened picture.png"));
        assert!(frame(&ctx, &mut app, 100.0 + SHOW_FOR - 0.5).contains("Opened picture.png"));
        assert!(
            !frame(&ctx, &mut app, 100.0 + SHOW_FOR + 0.1).contains("Opened"),
            "an old message still shows"
        );
        assert_eq!(app.message, None);
        // The hint comes back in its place.
        assert!(frame(&ctx, &mut app, 120.0).contains("Ctrl+scroll"));
        // The same words set again later count as a new message.
        app.message = Some("Saved".into());
        frame(&ctx, &mut app, 200.0);
        frame(&ctx, &mut app, 205.0);
        let again = String::from("Saved");
        app.message = Some(again);
        assert!(frame(&ctx, &mut app, 210.0).contains("Saved"));
        assert!(
            frame(&ctx, &mut app, 217.0).contains("Saved"),
            "time started again"
        );
        assert!(!frame(&ctx, &mut app, 218.5).contains("Saved"));
    }

    #[test]
    fn problems_stay_longer() {
        let ctx = egui::Context::default();
        let mut app = Ui::new();
        app.message = Some("Export failed: disk full".into());
        frame(&ctx, &mut app, 10.0);
        assert!(frame(&ctx, &mut app, 10.0 + SHOW_FOR + 1.0).contains("Export failed"));
        assert!(!frame(&ctx, &mut app, 10.0 + SHOW_PROBLEM_FOR + 0.1).contains("Export failed"));
        assert!(is_problem("Open failed: the reader was stopped"));
        assert!(!is_problem("New document, 100 x 100 px"));
    }

    /// A problem about the tool in use goes when another tool is chosen; a message about
    /// something done stays its time.
    #[test]
    fn a_tool_problem_goes_with_the_tool_but_a_done_message_stays() {
        use crate::persona::Tool;
        let ctx = egui::Context::default();
        let mut app = Ui::new();
        app.tool = Tool::Brush;
        app.message = Some("The layer is locked".into());
        assert!(frame(&ctx, &mut app, 10.0).contains("The layer is locked"));
        assert!(frame(&ctx, &mut app, 11.0).contains("The layer is locked"));
        app.tool = Tool::Move;
        assert!(
            !frame(&ctx, &mut app, 11.5).contains("locked"),
            "gone after the tool changed"
        );
        assert_eq!(app.message, None);
        // Set while the Move tool is in use: it stays with that tool.
        app.message = Some("The layer is hidden: show it to paint".into());
        assert!(frame(&ctx, &mut app, 12.0).contains("hidden"));
        assert!(frame(&ctx, &mut app, 13.0).contains("hidden"));
        app.message = Some("Opened picture.png".into());
        frame(&ctx, &mut app, 14.0);
        app.tool = Tool::Eraser;
        assert!(
            frame(&ctx, &mut app, 15.0).contains("Opened picture.png"),
            "a message about something done keeps its time"
        );
        assert!(is_about_the_tool("Select a layer first"));
        assert!(!is_about_the_tool("Saved drawing.nvp"));
        assert!(!is_about_the_tool("Selected 3 layers"));
    }

    #[test]
    fn a_clock_that_goes_back_does_not_keep_a_message_forever() {
        let mut app = Ui::new();
        app.message = Some("Hello".into());
        assert!(expire(&mut app, 50.0).is_some());
        // A new window clock restarts the time instead of waiting out the old one.
        assert!(expire(&mut app, 1.0).is_some());
        assert!(expire(&mut app, 1.0 + SHOW_FOR + 0.1).is_none());
        assert_eq!(app.message, None);
    }

    #[test]
    fn tool_hints_and_notes_are_about_the_tool() {
        assert!(is_about_the_tool(
            "Painting on a new pixel layer above Shape 1"
        ));
        assert!(is_about_the_tool("Click a corner to round it"));
        assert!(is_about_the_tool("Hold Shift to keep the ratio"));
        assert!(!is_about_the_tool("Opened picture.png"));
        assert!(!is_about_the_tool("Saved"));
    }
}
