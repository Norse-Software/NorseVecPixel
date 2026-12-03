//! Symbols: an object drawn once and used many times. The *master* is a hidden group; every
//! *instance* is a visible group that holds a copy of the master's layers and has its own place,
//! size, opacity and blend mode. Updating the symbol replaces the contents of all instances with
//! fresh copies of the master's layers (see `SyncSymbol`), so a change is made once.
//!
//! Instances are plain groups, so drawing, effects, export and the file format need nothing
//! special; the document only remembers which group is a master and which are instances.

use crate::layer::LayerId;

/// Most symbols a document may hold.
pub const MAX_SYMBOLS: usize = 200;
const NAME_LIMIT: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    /// Never reused within a session, so undo can bring a deleted symbol back under its id.
    pub id: u32,
    pub name: String,
    /// The hidden group that holds the symbol's layers.
    pub master: LayerId,
    /// A page master (see `Artboard::master`): the canvas place of the page it was made on, so
    /// that placing it on another page moves it by the difference. `None`: an ordinary symbol.
    pub page_origin: Option<(i32, i32)>,
}

/// A usable symbol name: control characters removed, trimmed, at most 80 characters, and
/// "Symbol" if nothing is left.
pub fn clean_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(NAME_LIMIT)
        .collect();
    let s = s.trim();
    if s.is_empty() {
        "Symbol".into()
    } else {
        s.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  Logo \t"), "Logo");
        assert_eq!(clean_name(""), "Symbol");
        assert_eq!(clean_name("\n\t"), "Symbol");
        assert_eq!(clean_name(&"x".repeat(300)).chars().count(), 80);
    }
}
