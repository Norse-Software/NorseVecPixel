//! The interface language and text direction as the rest of the program sees them: the settings
//! are applied once per frame (`sync`), menu titles and similar fixed English keys are looked up
//! (`menu_title`), and rows that start or end a bar are laid out for the direction
//! (`start_layout`, `end_layout`). The messages themselves are in `assets/lang/*.ftl`
//! (crate `nvp-i18n`; translators' guide in `docs/LOCALISATION.md`).

use nvp_i18n::Direction;
use std::cell::RefCell;

thread_local! {
    static LAST: RefCell<Option<(String, Direction)>> = const { RefCell::new(None) };
}

/// Applies the language and direction settings to this thread; does nothing when they are the
/// ones already applied (it is called every frame).
pub fn sync(language: &str, direction: Direction) {
    let same = LAST.with(|l| {
        l.borrow()
            .as_ref()
            .is_some_and(|(lang, dir)| lang == language && *dir == direction)
    });
    if same {
        return;
    }
    nvp_i18n::set_language(language);
    nvp_i18n::set_direction(direction);
    LAST.with(|l| *l.borrow_mut() = Some((language.to_string(), direction)));
}

/// The text of a top-level menu from its English title (the English words stay in the code as
/// the key, so the menu scanner and the menu table keep working).
pub fn menu_title(english: &'static str) -> &'static str {
    match english {
        "File" => nvp_i18n::tr("menu-file"),
        "Edit" => nvp_i18n::tr("menu-edit"),
        "Document" => nvp_i18n::tr("menu-document"),
        "Text" => nvp_i18n::tr("menu-text"),
        "Vector" => nvp_i18n::tr("menu-vector"),
        "Pixel" => nvp_i18n::tr("menu-pixel"),
        "Layer" => nvp_i18n::tr("menu-layer"),
        "View" => nvp_i18n::tr("menu-view"),
        "Window" => nvp_i18n::tr("menu-window"),
        "Plugins" => nvp_i18n::tr("menu-plugins"),
        "Help" => nvp_i18n::tr("menu-help"),
        other => other,
    }
}

/// The layout of a row that starts at the reading start (left, or right when mirrored).
pub fn start_layout() -> egui::Layout {
    if nvp_i18n::is_rtl() {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    }
}

/// Runs `row` in the current layout, or in a right-to-left one when the interface is mirrored
/// (the bars at the top: logo and menus start at the right edge).
pub fn mirrored_row(ui: &mut egui::Ui, row: impl FnOnce(&mut egui::Ui)) {
    if nvp_i18n::is_rtl() {
        ui.with_layout(start_layout(), row);
    } else {
        row(ui);
    }
}

/// The layout of a row that starts at the reading end (right, or left when mirrored): items
/// added first sit at the window edge.
pub fn end_layout() -> egui::Layout {
    if nvp_i18n::is_rtl() {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::right_to_left(egui::Align::Center)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_choose_the_language_and_the_direction_and_a_repeat_changes_nothing() {
        sync("nb", Direction::Auto);
        assert_eq!(nvp_i18n::current().code, "nb");
        assert!(!nvp_i18n::is_rtl());
        assert_eq!(menu_title("File"), "Fil");
        sync("nb", Direction::Rtl);
        assert!(nvp_i18n::is_rtl());
        assert!(nvp_i18n::is_rtl(), "a second call keeps it");
        sync("qps-plocm", Direction::Auto);
        assert!(nvp_i18n::is_rtl(), "the pseudo language runs right to left");
        sync("", Direction::Ltr);
        assert_eq!(nvp_i18n::current().code, "en-US");
        assert!(!nvp_i18n::is_rtl());
        assert_eq!(menu_title("File"), "File");
        assert_eq!(menu_title("Something else"), "Something else");
    }

    #[test]
    fn a_row_that_ends_a_bar_swaps_sides_with_the_direction() {
        sync("en-US", Direction::Ltr);
        assert!(end_layout().prefer_right_to_left());
        assert!(!start_layout().prefer_right_to_left());
        sync("en-US", Direction::Rtl);
        assert!(!end_layout().prefer_right_to_left());
        assert!(start_layout().prefer_right_to_left());
        sync("en-US", Direction::Ltr);
    }
}
