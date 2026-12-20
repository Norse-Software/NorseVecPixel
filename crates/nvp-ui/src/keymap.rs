//! Keyboard shortcuts: the list of actions that can have one, the standard keys, and the
//! user's own choices (kept in `~/.config/norsevecpixel/shortcuts.txt`, one `action=Ctrl+S` line
//! per action that differs from the standard; `action=` means no shortcut).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{Key, KeyboardShortcut, Modifiers};

use crate::persona::Tool;

/// A key with the modifiers that must be held. `ctrl` is Ctrl (Cmd on a Mac).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl Shortcut {
    pub const fn new(ctrl: bool, shift: bool, alt: bool, key: Key) -> Self {
        Self {
            ctrl,
            shift,
            alt,
            key,
        }
    }

    pub const fn key(key: Key) -> Self {
        Self::new(false, false, false, key)
    }

    pub const fn ctrl(key: Key) -> Self {
        Self::new(true, false, false, key)
    }

    pub const fn ctrl_shift(key: Key) -> Self {
        Self::new(true, true, false, key)
    }

    pub fn to_egui(self) -> KeyboardShortcut {
        let mut m = Modifiers::NONE;
        if self.ctrl {
            m |= Modifiers::COMMAND;
        }
        if self.shift {
            m |= Modifiers::SHIFT;
        }
        if self.alt {
            m |= Modifiers::ALT;
        }
        KeyboardShortcut::new(m, self.key)
    }

    /// More modifiers first: Ctrl+Shift+Z must be tried before Ctrl+Z.
    pub fn specificity(self) -> u8 {
        u8::from(self.ctrl) + u8::from(self.shift) + u8::from(self.alt)
    }

    /// How the key is written to people (`Ctrl+Shift+S`, `;`, `Right`).
    pub fn label(self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        s.push_str(key_label(self.key));
        s
    }

    /// The form written to the file: modifiers and egui's own key name.
    pub fn to_text(self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        s.push_str(self.key.name());
        s
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut out = Self::new(false, false, false, Key::A);
        let parts: Vec<&str> = text.split('+').collect();
        let (key, mods) = parts.split_last()?;
        for m in mods {
            match m.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" | "command" => out.ctrl = true,
                "shift" => out.shift = true,
                "alt" => out.alt = true,
                _ => return None,
            }
        }
        // `Ctrl++` has an empty last part: the key is the plus sign itself.
        let key = key.trim();
        out.key = Key::from_name(key)?;
        Some(out)
    }
}

fn key_label(key: Key) -> &'static str {
    match key {
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Semicolon => ";",
        Key::Colon => ":",
        Key::Quote => "'",
        Key::Equals => "=",
        Key::Plus => "+",
        Key::Minus => "-",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Backtick => "`",
        Key::ArrowRight => "Right",
        Key::ArrowLeft => "Left",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        other => other.name(),
    }
}

/// Everything that can be given a shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    New,
    Open,
    Save,
    SaveAs,
    Close,
    Undo,
    Redo,
    Preferences,
    SelectAll,
    Deselect,
    InvertSelection,
    FillSelection,
    DuplicateLayer,
    RenameLayer,
    Group,
    Ungroup,
    FitToWindow,
    ActualSize,
    ZoomIn,
    ZoomOut,
    RotateRight,
    RotateLeft,
    ResetRotation,
    ToggleRulers,
    ToggleGuides,
    ToggleGrid,
    ToggleSnapping,
    TogglePanels,
    ViewMask,
    InvertMask,
    ExportEverything,
    Print,
    QuickMask,
    MergeDown,
    StampVisible,
    CommandPalette,
    Help,
    FreeTransform,
    TransformAgain,
    SelectAndMask,
    /// Timeline keys: only in the Effects persona, where they come before the tool keys.
    Anim(AnimKey),
    Tool(Tool),
}

/// A property group the timeline keys show or key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnimProp {
    Anchor,
    Position,
    Scale,
    Rotation,
    Opacity,
}

impl AnimProp {
    pub const ALL: [AnimProp; 5] = [
        AnimProp::Anchor,
        AnimProp::Position,
        AnimProp::Scale,
        AnimProp::Rotation,
        AnimProp::Opacity,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AnimProp::Anchor => "Anchor Point",
            AnimProp::Position => "Position",
            AnimProp::Scale => "Scale",
            AnimProp::Rotation => "Rotation",
            AnimProp::Opacity => "Opacity",
        }
    }

    pub fn key(self) -> Key {
        match self {
            AnimProp::Anchor => Key::A,
            AnimProp::Position => Key::P,
            AnimProp::Scale => Key::S,
            AnimProp::Rotation => Key::R,
            AnimProp::Opacity => Key::T,
        }
    }
}

/// What a timeline key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnimKey {
    PlayPause,
    /// Shows only this property in the open layer rows.
    Show(AnimProp),
    /// Adds this property to the ones shown.
    AddShow(AnimProp),
    /// Adds or removes a key of this property at the playhead.
    KeyAt(AnimProp),
    ShowAnimated,
    ShowAll,
    PrevKey,
    NextKey,
    EasyEase,
    Start,
    End,
    PrevFrame,
    NextFrame,
    AddMarker,
    PrevMarker,
    NextMarker,
    NewBlankCel,
    DuplicateCel,
    OnionSkin,
}

impl AnimKey {
    pub fn all() -> Vec<AnimKey> {
        let mut v = vec![AnimKey::PlayPause];
        v.extend(AnimProp::ALL.iter().map(|p| AnimKey::Show(*p)));
        v.extend(AnimProp::ALL.iter().map(|p| AnimKey::AddShow(*p)));
        v.extend(AnimProp::ALL.iter().map(|p| AnimKey::KeyAt(*p)));
        v.extend([
            AnimKey::ShowAnimated,
            AnimKey::ShowAll,
            AnimKey::PrevKey,
            AnimKey::NextKey,
            AnimKey::EasyEase,
            AnimKey::Start,
            AnimKey::End,
            AnimKey::PrevFrame,
            AnimKey::NextFrame,
            AnimKey::AddMarker,
            AnimKey::PrevMarker,
            AnimKey::NextMarker,
            AnimKey::NewBlankCel,
            AnimKey::DuplicateCel,
            AnimKey::OnionSkin,
        ]);
        v
    }

    pub fn label(self) -> String {
        match self {
            AnimKey::PlayPause => "Play or Pause".into(),
            AnimKey::Show(p) => format!("Show Only {}", p.label()),
            AnimKey::AddShow(p) => format!("Also Show {}", p.label()),
            AnimKey::KeyAt(p) => format!("Key {} at the Playhead", p.label()),
            AnimKey::ShowAnimated => "Show Animated Properties".into(),
            AnimKey::ShowAll => "Show Every Property".into(),
            AnimKey::PrevKey => "Previous Key".into(),
            AnimKey::NextKey => "Next Key".into(),
            AnimKey::EasyEase => "Easy Ease the Selected Keys".into(),
            AnimKey::Start => "Go to the Work Area Start".into(),
            AnimKey::End => "Go to the Work Area End".into(),
            AnimKey::PrevFrame => "Previous Frame".into(),
            AnimKey::NextFrame => "Next Frame".into(),
            AnimKey::AddMarker => "Add a Marker at the Playhead".into(),
            AnimKey::PrevMarker => "Previous Marker".into(),
            AnimKey::NextMarker => "Next Marker".into(),
            AnimKey::NewBlankCel => "New Blank Cel at the Playhead".into(),
            AnimKey::DuplicateCel => "Duplicate the Cel at the Playhead".into(),
            AnimKey::OnionSkin => "Onion Skin On or Off".into(),
        }
    }

    pub fn default_shortcut(self) -> Shortcut {
        use Key::*;
        match self {
            AnimKey::PlayPause => Shortcut::key(Space),
            AnimKey::Show(p) => Shortcut::key(p.key()),
            AnimKey::AddShow(p) => Shortcut::new(false, true, false, p.key()),
            AnimKey::KeyAt(p) => Shortcut::new(false, true, true, p.key()),
            AnimKey::ShowAnimated => Shortcut::key(U),
            AnimKey::ShowAll => Shortcut::key(O),
            AnimKey::PrevKey => Shortcut::key(J),
            AnimKey::NextKey => Shortcut::key(K),
            AnimKey::EasyEase => Shortcut::key(F9),
            AnimKey::Start => Shortcut::key(Home),
            AnimKey::End => Shortcut::key(End),
            AnimKey::PrevFrame => Shortcut::key(Comma),
            AnimKey::NextFrame => Shortcut::key(Period),
            AnimKey::AddMarker => Shortcut::key(M),
            AnimKey::PrevMarker => Shortcut::new(false, true, false, J),
            AnimKey::NextMarker => Shortcut::new(false, true, false, K),
            AnimKey::NewBlankCel => Shortcut::key(F7),
            AnimKey::DuplicateCel => Shortcut::key(F6),
            AnimKey::OnionSkin => Shortcut::new(false, false, true, O),
        }
    }
}

/// The non-tool actions, in the order the editor lists them.
const PLAIN: [Action; 40] = [
    Action::New,
    Action::Open,
    Action::Save,
    Action::SaveAs,
    Action::Close,
    Action::ExportEverything,
    Action::Print,
    Action::Preferences,
    Action::Undo,
    Action::Redo,
    Action::SelectAll,
    Action::Deselect,
    Action::InvertSelection,
    Action::FillSelection,
    Action::DuplicateLayer,
    Action::RenameLayer,
    Action::Group,
    Action::Ungroup,
    Action::FitToWindow,
    Action::ActualSize,
    Action::ZoomIn,
    Action::ZoomOut,
    Action::RotateRight,
    Action::RotateLeft,
    Action::ResetRotation,
    Action::ToggleRulers,
    Action::ToggleGuides,
    Action::ToggleGrid,
    Action::ToggleSnapping,
    Action::TogglePanels,
    Action::ViewMask,
    Action::QuickMask,
    Action::SelectAndMask,
    Action::MergeDown,
    Action::StampVisible,
    Action::InvertMask,
    Action::FreeTransform,
    Action::TransformAgain,
    Action::CommandPalette,
    Action::Help,
];

impl Action {
    /// Every action: the plain ones, then one per tool.
    pub fn all() -> Vec<Action> {
        PLAIN
            .iter()
            .copied()
            .chain(AnimKey::all().into_iter().map(Action::Anim))
            .chain(Tool::ALL.iter().map(|t| Action::Tool(*t)))
            .collect()
    }

    /// Timeline keys and tool keys never run in the same persona, so they may share a key.
    pub fn may_share(self, other: Action) -> bool {
        matches!(
            (self, other),
            (Action::Anim(_), Action::Tool(_)) | (Action::Tool(_), Action::Anim(_))
        )
    }

    /// Which keys may be bound twice (see `may_share`): 1 for timeline keys, 0 for the rest.
    fn scope(self) -> u8 {
        u8::from(matches!(self, Action::Anim(_)))
    }

    /// The name in the shortcuts file.
    pub fn id(self) -> String {
        match self {
            Action::Tool(t) => format!("tool:{t:?}"),
            Action::Anim(k) => format!("anim:{k:?}"),
            other => format!("{other:?}"),
        }
    }

    pub fn from_id(id: &str) -> Option<Action> {
        Action::all().into_iter().find(|a| a.id() == id)
    }

    pub fn label(self) -> String {
        match self {
            Action::New => "New".into(),
            Action::Open => "Open".into(),
            Action::Save => "Save".into(),
            Action::SaveAs => "Save As".into(),
            Action::Close => "Close".into(),
            Action::Undo => "Undo".into(),
            Action::Redo => "Redo".into(),
            Action::Preferences => "Preferences".into(),
            Action::SelectAll => "Select All".into(),
            Action::Deselect => "Deselect".into(),
            Action::InvertSelection => "Invert Selection".into(),
            Action::FillSelection => "Fill Selection".into(),
            Action::DuplicateLayer => "Duplicate Layer".into(),
            Action::RenameLayer => "Rename Layer".into(),
            Action::Group => "Group Layers".into(),
            Action::Ungroup => "Ungroup".into(),
            Action::FitToWindow => "Zoom to Fit".into(),
            Action::ActualSize => "Actual Size".into(),
            Action::ZoomIn => "Zoom In".into(),
            Action::ZoomOut => "Zoom Out".into(),
            Action::RotateRight => "Rotate View Clockwise".into(),
            Action::RotateLeft => "Rotate View Counter-clockwise".into(),
            Action::ResetRotation => "Reset Canvas Rotation".into(),
            Action::ToggleRulers => "Show or Hide Rulers".into(),
            Action::ToggleGuides => "Show or Hide Guides".into(),
            Action::ToggleGrid => "Show or Hide Grid".into(),
            Action::ToggleSnapping => "Snapping On or Off".into(),
            Action::TogglePanels => "Show or Hide All Panels".into(),
            Action::ViewMask => "View Layer Mask".into(),
            Action::InvertMask => "Invert Layer Mask".into(),
            Action::ExportEverything => "Export Everything".into(),
            Action::Print => "Print".into(),
            Action::QuickMask => "Quick Mask Mode".into(),
            Action::MergeDown => "Merge Down".into(),
            Action::StampVisible => "Stamp Visible".into(),
            Action::CommandPalette => "Command Palette".into(),
            Action::Help => "Help for the Current Tool".into(),
            Action::FreeTransform => "Free Transform".into(),
            Action::TransformAgain => "Transform Again".into(),
            Action::SelectAndMask => "Select and Mask".into(),
            Action::Anim(k) => k.label(),
            Action::Tool(t) => format!("{} tool", t.label()),
        }
    }

    /// The heading the editor lists it under.
    pub fn group(self) -> &'static str {
        match self {
            Action::New
            | Action::Open
            | Action::Save
            | Action::SaveAs
            | Action::Close
            | Action::ExportEverything
            | Action::Print
            | Action::Preferences => "File",
            Action::Undo
            | Action::Redo
            | Action::SelectAll
            | Action::Deselect
            | Action::InvertSelection
            | Action::FillSelection => "Edit",
            Action::DuplicateLayer
            | Action::RenameLayer
            | Action::Group
            | Action::Ungroup
            | Action::MergeDown
            | Action::StampVisible
            | Action::InvertMask
            | Action::FreeTransform
            | Action::TransformAgain => "Layers",
            Action::QuickMask | Action::SelectAndMask => "Edit",
            Action::CommandPalette | Action::Help => "Help",
            Action::Tool(_) => "Tools",
            Action::Anim(_) => "Timeline (Effects persona)",
            _ => "View",
        }
    }

    /// Whether the shortcut also works while a text field has the keyboard.
    pub fn works_while_typing(self) -> bool {
        matches!(self, Action::Undo | Action::Redo)
    }

    /// The standard shortcut, if any.
    pub fn default_shortcut(self) -> Option<Shortcut> {
        use Key::*;
        Some(match self {
            Action::New => Shortcut::ctrl(N),
            Action::Open => Shortcut::ctrl(O),
            Action::Save => Shortcut::ctrl(S),
            Action::SaveAs => Shortcut::ctrl_shift(S),
            Action::Close => Shortcut::ctrl(W),
            Action::ExportEverything => Shortcut::ctrl_shift(E),
            Action::Print => Shortcut::ctrl(P),
            Action::Preferences => Shortcut::ctrl(Comma),
            Action::Undo => Shortcut::ctrl(Z),
            Action::Redo => Shortcut::ctrl_shift(Z),
            Action::SelectAll => Shortcut::ctrl(A),
            Action::Deselect => Shortcut::ctrl(D),
            Action::InvertSelection => Shortcut::ctrl_shift(I),
            Action::FillSelection => Shortcut::new(false, false, true, Backspace),
            Action::DuplicateLayer => Shortcut::ctrl(J),
            Action::RenameLayer => Shortcut::key(F2),
            Action::Group => Shortcut::ctrl(G),
            Action::Ungroup => Shortcut::ctrl_shift(G),
            Action::FitToWindow => Shortcut::ctrl(Num0),
            Action::ActualSize => Shortcut::ctrl(Num1),
            Action::ZoomIn => Shortcut::key(Equals),
            Action::ZoomOut => Shortcut::key(Minus),
            Action::RotateRight => Shortcut::ctrl(ArrowRight),
            Action::RotateLeft => Shortcut::ctrl(ArrowLeft),
            Action::ResetRotation => Shortcut::ctrl(ArrowUp),
            Action::ToggleRulers => Shortcut::ctrl(R),
            Action::ToggleGuides => Shortcut::ctrl(Semicolon),
            Action::ToggleGrid => Shortcut::ctrl(Quote),
            Action::ToggleSnapping => Shortcut::ctrl_shift(Semicolon),
            Action::TogglePanels => Shortcut::key(Tab),
            Action::ViewMask => Shortcut::key(Backslash),
            Action::InvertMask => Shortcut::ctrl(I),
            Action::QuickMask => Shortcut::key(Q),
            Action::MergeDown => Shortcut::ctrl(E),
            Action::StampVisible => Shortcut::new(true, true, true, E),
            Action::CommandPalette => Shortcut::ctrl(K),
            Action::Help => Shortcut::key(F1),
            Action::FreeTransform => Shortcut::ctrl(T),
            Action::TransformAgain => Shortcut::ctrl_shift(T),
            Action::SelectAndMask => Shortcut::new(true, false, true, R),
            Action::Anim(k) => k.default_shortcut(),
            Action::Tool(t) => Shortcut::key(match t {
                Tool::Move => V,
                Tool::Crop => C,
                Tool::Marquee => M,
                Tool::Lasso => L,
                Tool::MagicWand => W,
                Tool::QuickSelect => R,
                Tool::Brush => B,
                Tool::Eraser => E,
                Tool::CloneStamp => S,
                Tool::Fill => G,
                Tool::Shape => U,
                Tool::Pen => P,
                Tool::Node => A,
                Tool::Pencil => N,
                Tool::Text => T,
                Tool::Eyedropper => I,
                Tool::Hand => H,
                Tool::Artboard => O,
                Tool::Slice => K,
                Tool::Knife => X,
                Tool::Scissors => J,
                Tool::TextFrame => F,
                Tool::TextOnPath => Y,
                _ => return None,
            }),
        })
    }
}

/// Who has which shortcut.
#[derive(Clone, Debug, PartialEq)]
pub struct Keymap {
    map: HashMap<Action, Option<Shortcut>>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            map: Action::all()
                .into_iter()
                .map(|a| (a, a.default_shortcut()))
                .collect(),
        }
    }
}

impl Keymap {
    pub fn default_file() -> Option<PathBuf> {
        let recent = crate::recent::Recent::default_file()?;
        Some(recent.with_file_name("shortcuts.txt"))
    }

    pub fn get(&self, a: Action) -> Option<Shortcut> {
        self.map.get(&a).copied().flatten()
    }

    /// Gives `a` the shortcut `s` (or none). A shortcut belongs to one action: whoever had it
    /// loses it, and that action is returned.
    pub fn set(&mut self, a: Action, s: Option<Shortcut>) -> Option<Action> {
        let mut taken_from = None;
        if let Some(sc) = s {
            for (other, slot) in &mut self.map {
                if *other != a && *slot == Some(sc) && !a.may_share(*other) {
                    *slot = None;
                    taken_from = Some(*other);
                }
            }
        }
        self.map.insert(a, s);
        taken_from
    }

    pub fn reset(&mut self, a: Action) -> Option<Action> {
        self.set(a, a.default_shortcut())
    }

    /// Whether `a` has its standard shortcut.
    pub fn is_default(&self, a: Action) -> bool {
        self.get(a) == a.default_shortcut()
    }

    /// The text to put after a menu item: four spaces and the shortcut, or nothing.
    pub fn hint(&self, a: Action) -> String {
        self.get(a)
            .map_or_else(String::new, |s| format!("    {}", s.label()))
    }

    /// The bindings in the order to try them: most modifiers first.
    pub fn bindings(&self) -> Vec<(Action, Shortcut)> {
        let mut v: Vec<(Action, Shortcut)> = Action::all()
            .into_iter()
            .filter_map(|a| self.get(a).map(|s| (a, s)))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.specificity()));
        v
    }

    /// Only the lines that differ from the standard.
    pub fn to_text(&self) -> String {
        let mut out = String::from(
            "# Norse Vecpixel keyboard shortcuts: action=Ctrl+Shift+S, empty = none\n",
        );
        for a in Action::all() {
            if !self.is_default(a) {
                out.push_str(&format!(
                    "{}={}\n",
                    a.id(),
                    self.get(a).map_or_else(String::new, Shortcut::to_text)
                ));
            }
        }
        out
    }

    /// Reads a file; lines it does not understand are ignored. The same shortcut given twice
    /// stays with the first action in the file.
    pub fn parse(text: &str) -> Self {
        let mut k = Self::default();
        let mut changes = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some((id, value)) = line.split_once('=') else {
                continue;
            };
            let Some(action) = Action::from_id(id.trim()) else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                changes.push((action, None));
            } else if let Some(s) = Shortcut::parse(value) {
                changes.push((action, Some(s)));
            }
        }
        // Frees every changed action first, so a swap of two shortcuts loads as written.
        for (a, _) in &changes {
            k.map.insert(*a, None);
        }
        let mut claimed = std::collections::HashSet::new();
        for (a, s) in changes {
            match s {
                Some(sc) if !claimed.insert((a.scope(), sc)) => {}
                Some(sc) => {
                    k.set(a, Some(sc));
                }
                None => {}
            }
        }
        k
    }

    /// Whether `text` looks like a shortcut file: it has our heading, or at least one line that
    /// names a known action. (`parse` ignores what it does not understand, so without this a
    /// random text file would silently reset every shortcut.)
    pub fn recognises(text: &str) -> bool {
        text.lines().any(|l| {
            let l = l.trim();
            l.starts_with("# Norse Vecpixel keyboard shortcuts")
                || l.split_once('=')
                    .is_some_and(|(id, _)| Action::from_id(id.trim()).is_some())
        })
    }

    pub fn load(path: Option<&Path>) -> Self {
        path.and_then(|p| std::fs::read_to_string(p).ok())
            .map_or_else(Self::default, |t| Self::parse(&t))
    }

    pub fn save(&self, path: Option<&Path>) {
        let Some(path) = path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if self == &Self::default() {
            let _ = std::fs::remove_file(path);
            return;
        }
        let tmp = path.with_extension("txt.tmp");
        if std::fs::write(&tmp, self.to_text()).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_keys_have_no_duplicates() {
        let k = Keymap::default();
        let mut seen = std::collections::HashMap::new();
        for (a, s) in k.bindings() {
            // Timeline keys and tool keys are apart: they are checked each on their own.
            if let Some(other) = seen.insert((a.scope(), s), a) {
                panic!("{a:?} and {other:?} both use {}", s.label());
            }
        }
    }

    #[test]
    fn timeline_keys_share_letters_only_with_tool_keys_and_come_first() {
        let k = Keymap::default();
        let binds = k.bindings();
        for (a, s) in &binds {
            if let Action::Anim(_) = a {
                for (b, t) in &binds {
                    if a != b && s == t {
                        assert!(a.may_share(*b), "{a:?} and {b:?} share {}", s.label());
                    }
                }
            }
        }
        // Same key, same modifiers: the timeline key is tried before the tool key.
        let at = |x: Action| binds.iter().position(|(a, _)| *a == x).unwrap();
        assert!(at(Action::Anim(AnimKey::Show(AnimProp::Position))) < at(Action::Tool(Tool::Pen)));
        assert!(
            at(Action::Anim(AnimKey::KeyAt(AnimProp::Position)))
                < at(Action::Anim(AnimKey::AddShow(AnimProp::Position)))
        );
        // Rebinding a timeline key to a tool's letter leaves the tool its key, but another
        // timeline key loses it.
        let mut k = Keymap::default();
        let lost = k.set(
            Action::Anim(AnimKey::PlayPause),
            Some(Shortcut::key(Key::B)),
        );
        assert_eq!(lost, None);
        assert_eq!(
            k.get(Action::Tool(Tool::Brush)),
            Some(Shortcut::key(Key::B))
        );
        let lost = k.set(Action::Anim(AnimKey::NextKey), Some(Shortcut::key(Key::B)));
        assert_eq!(lost, Some(Action::Anim(AnimKey::PlayPause)));
        // And it is written and read back.
        let back = Keymap::parse(&k.to_text());
        assert_eq!(back, k);
    }

    #[test]
    fn every_action_has_a_label_and_an_id_that_reads_back() {
        for a in Action::all() {
            assert!(!a.label().is_empty());
            assert_eq!(Action::from_id(&a.id()), Some(a), "{a:?}");
        }
        assert_eq!(Action::from_id("nonsense"), None);
    }

    #[test]
    fn shortcuts_are_written_and_read_back_and_shown_plainly() {
        for a in Action::all() {
            if let Some(s) = a.default_shortcut() {
                assert_eq!(Shortcut::parse(&s.to_text()), Some(s), "{a:?}");
            }
        }
        let s = Shortcut::ctrl_shift(Key::S);
        assert_eq!(s.label(), "Ctrl+Shift+S");
        assert_eq!(Shortcut::ctrl(Key::Comma).label(), "Ctrl+,");
        assert_eq!(
            Shortcut::parse("ctrl+shift+s"),
            Some(s),
            "case does not matter"
        );
        assert_eq!(Shortcut::parse("Ctrl+Shift+S"), Some(s));
        assert_eq!(Shortcut::parse("Hyper+S"), None);
    }

    #[test]
    fn the_more_specific_shortcut_is_tried_first() {
        let k = Keymap::default();
        let order: Vec<Action> = k.bindings().into_iter().map(|(a, _)| a).collect();
        let at = |a| order.iter().position(|x| *x == a).unwrap();
        assert!(at(Action::Redo) < at(Action::Undo));
        assert!(at(Action::SaveAs) < at(Action::Save));
        assert!(at(Action::Ungroup) < at(Action::Group));
    }

    #[test]
    fn taking_a_shortcut_takes_it_from_the_one_who_had_it() {
        let mut k = Keymap::default();
        let lost = k.set(Action::Tool(Tool::Crop), Some(Shortcut::key(Key::B)));
        assert_eq!(lost, Some(Action::Tool(Tool::Brush)));
        assert_eq!(k.get(Action::Tool(Tool::Brush)), None);
        assert_eq!(k.get(Action::Tool(Tool::Crop)), Some(Shortcut::key(Key::B)));
        k.reset(Action::Tool(Tool::Crop));
        assert_eq!(k.get(Action::Tool(Tool::Crop)), Some(Shortcut::key(Key::C)));
    }

    #[test]
    fn only_changes_are_saved_and_a_swap_loads_as_written() {
        assert!(
            Keymap::default()
                .to_text()
                .lines()
                .all(|l| l.starts_with('#')),
            "nothing but the comment"
        );
        let mut k = Keymap::default();
        k.set(Action::Save, None);
        // Swap the keys of two tools.
        let (b, e) = (Action::Tool(Tool::Brush), Action::Tool(Tool::Eraser));
        k.map.insert(b, Some(Shortcut::key(Key::E)));
        k.map.insert(e, Some(Shortcut::key(Key::B)));
        let text = k.to_text();
        assert!(text.contains("Save=\n"));
        let back = Keymap::parse(&text);
        assert_eq!(back, k);
        // The same key twice in a file: the first line wins.
        let dup = Keymap::parse("tool:Crop=Q\ntool:Lasso=Q\n");
        assert_eq!(
            dup.get(Action::Tool(Tool::Crop)),
            Some(Shortcut::key(Key::Q))
        );
        assert_eq!(dup.get(Action::Tool(Tool::Lasso)), None);
        // Rubbish lines are ignored.
        assert_eq!(Keymap::parse("???\nSave=Hyper+S\nNew\n"), Keymap::default());
    }
}
