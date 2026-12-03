//! What headless mode (`norsevecpixel --mcp`, `--run`, `--render`) does with the few commands
//! that only make sense with a window and a person in front of it. Everything else in the
//! registry runs headless unchanged: there is ONE registry and no second code path.
//!
//! A command listed here is left out of headless tools/list and refused by `api_dispatch` with
//! the reason given (written for an agent, saying what to use instead). The list is kept as a
//! table rather than a field on every `Spec` so that the 280-odd command entries stay as they
//! are; a test checks that every name here is a real command.

/// Commands that need the window, with the reason (follows the command name in the error).
pub const WINDOW_ONLY: &[(&str, &str)] = &[
    (
        "render_screenshot",
        "needs the program window, and there is none in headless mode (nobody watches a canvas); \
         use render_document for a picture of the document, or render_layer for one layer",
    ),
    (
        "workspace_list",
        "is about the panels of a person's window; headless mode has no interface",
    ),
    (
        "workspace_save",
        "is about the panels of a person's window; headless mode has no interface",
    ),
    (
        "workspace_load",
        "is about the panels of a person's window; headless mode has no interface",
    ),
    (
        "workspace_delete",
        "is about the panels of a person's window; headless mode has no interface",
    ),
    (
        "workspace_reset",
        "is about the panels of a person's window; headless mode has no interface",
    ),
    (
        "shortcuts_export",
        "is about a person's keyboard shortcuts; headless mode has no keyboard or interface",
    ),
    (
        "shortcuts_import",
        "is about a person's keyboard shortcuts; headless mode has no keyboard or interface",
    ),
];

/// Why `name` is refused headless, or `None` when it runs.
pub fn refusal(name: &str) -> Option<&'static str> {
    WINDOW_ONLY
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, why)| *why)
}

/// Whether a command needs the window (it is refused headless).
pub fn needs_window(name: &str) -> bool {
    refusal(name).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_window_only_command_exists_and_gives_a_reason() {
        for (name, why) in WINDOW_ONLY {
            assert!(
                super::super::find(name).is_some(),
                "{name} is not a command"
            );
            assert!(why.len() > 30, "{name}: say what to do instead");
        }
        assert!(needs_window("render_screenshot"));
        assert!(!needs_window("render_document"));
    }
}
