//! Clocks of layers and clips (time remap, stretch, reverse, freeze frame, loops, speed
//! ramps), symbols as clips with their own timelines (precomps), and markers. The model is
//! `nvp_core::anim::clip`; every change here is one undo step.

use nvp_core::LayerId;
use nvp_core::anim::{LoopMode, Marker, Time, TimeMap, local_time, markers_chapters, markers_srt};

use crate::app::Ui;

/// What a marker list is written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerFormat {
    /// SubRip subtitles.
    Srt,
    /// A chapter list (`HH:MM:SS.mmm Name` lines).
    Chapters,
}

impl MarkerFormat {
    pub fn parse(w: &str) -> Option<MarkerFormat> {
        match w.trim().to_ascii_lowercase().as_str() {
            "srt" | "subtitles" => Some(MarkerFormat::Srt),
            "chapters" | "chapter" | "txt" => Some(MarkerFormat::Chapters),
            _ => None,
        }
    }
}

impl Ui {
    /// Sets (or removes with `None` or an identity map) the clock of a layer: one undo step.
    pub fn anim_set_time_map(&mut self, layer: LayerId, map: Option<TimeMap>) -> bool {
        if self.doc.layer(layer).is_none() {
            self.message = Some("That layer does not exist".into());
            return false;
        }
        let mut data = (*self.doc.anim_arc()).clone();
        data.set_time_map(layer, map);
        let changed = data != *self.doc.anim();
        self.anim_commit("Change layer time", data);
        changed
    }

    /// The clock of a layer (the identity when it has none).
    pub fn anim_time_map(&self, layer: LayerId) -> TimeMap {
        self.doc.anim().time_map(layer).cloned().unwrap_or_default()
    }

    /// Freezes the layer on the moment it shows at the playhead, or lets it run again.
    pub fn anim_toggle_freeze(&mut self, layer: LayerId) {
        let mut m = self.anim_time_map(layer);
        if m.freeze.is_some() {
            m.freeze = None;
        } else {
            m.freeze = Some(self.anim_local(layer));
        }
        self.anim_set_time_map(layer, Some(m));
    }

    /// A speed ramp on a layer: from `from` times normal speed at frame `a` to `to` at frame `b`,
    /// eased (it becomes the layer's time remap).
    pub fn anim_speed_ramp(&mut self, layer: LayerId, a: i64, b: i64, from: f64, to: f64) -> bool {
        let s = self.doc.anim().setup;
        let mut m = self.anim_time_map(layer);
        let keys = m.speed_ramp(
            s.fps.frame_time(a),
            s.fps.frame_time(b),
            from,
            to,
            s.duration,
        );
        m.remap = keys;
        m.freeze = None;
        self.anim_set_time_map(layer, Some(m))
    }

    /// Time remap on or off: on = two keys that keep the layer's time as it is now (at the
    /// work-area ends), which can then be changed and eased; off = no remap.
    pub fn anim_toggle_remap(&mut self, layer: LayerId) {
        let mut m = self.anim_time_map(layer);
        if !m.remap.is_empty() {
            m.remap.clear();
        } else {
            let s = self.doc.anim().setup;
            let len = s.duration;
            let a = s.work_start;
            let b = Time(s.work_end.0.max(a.0 + 1));
            let la = m.local(a, len).seconds();
            let lb = m.local(b, len).seconds();
            m.remap = vec![
                nvp_core::anim::Key::new(a, [la, 0.0, 0.0, 0.0]),
                nvp_core::anim::Key::new(b, [lb, 0.0, 0.0, 0.0]),
            ];
        }
        self.anim_set_time_map(layer, Some(m));
    }

    /// Makes the selected layers a precomp: a symbol with its own timeline whose instance takes
    /// their place (their animation now plays inside the clip). Returns (symbol, instance).
    pub fn anim_precomp_make(&mut self) -> Result<(u32, LayerId), String> {
        let before = self.doc.symbols().len();
        self.create_symbol();
        if self.doc.symbols().len() == before {
            return Err(self
                .message
                .clone()
                .unwrap_or_else(|| "Cannot make a precomp of the selection".into()));
        }
        let sym = self.doc.symbols().last().map(|s| s.id).ok_or("no symbol")?;
        let inst = self
            .selected
            .filter(|&i| self.doc.instance_symbol(i) == Some(sym))
            .ok_or("no instance")?;
        if let Some(name) = self.doc.layer(inst).map(|l| l.name.clone()) {
            let n = name.replacen("Symbol", "Precomp", 1);
            self.rename_symbol(sym, &n);
        }
        self.message = Some("Precomp made: its layers play inside the clip".into());
        Ok((sym, inst))
    }

    /// The breadcrumb of the timeline: "Timeline" and, while a precomp is edited in place, its
    /// name.
    pub fn anim_breadcrumb(&self) -> Vec<String> {
        let mut out = vec!["Timeline".to_string()];
        if let Some(e) = &self.symbol_edit
            && let Some(s) = self.doc.symbol(e.symbol)
        {
            out.push(s.name.clone());
        }
        out
    }

    /// Adds a marker at the playhead (or `at`), on the whole timeline or on `layer`. Returns its
    /// id.
    pub fn anim_add_marker(
        &mut self,
        name: &str,
        layer: Option<LayerId>,
        at: Option<Time>,
    ) -> Option<u32> {
        let t = at.unwrap_or(self.anim.time);
        let mut data = (*self.doc.anim_arc()).clone();
        let n = data.markers().len() + 1;
        let name = if name.trim().is_empty() {
            format!("Marker {n}")
        } else {
            name.to_string()
        };
        let id = data.add_marker(Marker {
            layer,
            colour: ((n - 1) % nvp_core::anim::MARKER_COLOURS.len()) as u8,
            ..Marker::new(t, &name)
        })?;
        self.anim_commit("Add marker", data);
        Some(id)
    }

    /// Replaces a marker (one undo step).
    pub fn anim_set_marker(&mut self, m: Marker) -> bool {
        let mut data = (*self.doc.anim_arc()).clone();
        if !data.set_marker(m) {
            return false;
        }
        self.anim_commit("Change marker", data);
        true
    }

    pub fn anim_delete_marker(&mut self, id: u32) -> bool {
        let mut data = (*self.doc.anim_arc()).clone();
        if data.remove_marker(id).is_none() {
            return false;
        }
        self.anim_commit("Delete marker", data);
        true
    }

    /// Jumps to the next (previous) marker: the timeline's and those of the selected layers.
    pub fn anim_jump_marker(&mut self, forward: bool) -> bool {
        let sel = self.selection();
        match self.doc.anim().marker_after(self.anim.time, forward, &sel) {
            Some(t) => {
                self.anim_set_time(t);
                true
            }
            None => false,
        }
    }

    /// The timeline markers as subtitles or a chapter list.
    pub fn anim_marker_text(&self, format: MarkerFormat) -> String {
        let a = self.doc.anim();
        match format {
            MarkerFormat::Srt => markers_srt(a.markers(), a.setup.duration),
            MarkerFormat::Chapters => markers_chapters(a.markers()),
        }
    }

    /// A short description of a layer's clock for the timeline ("x2", "reversed" ...).
    pub fn anim_clock_badge(&self, layer: LayerId) -> Option<String> {
        let m = self.doc.anim().time_map(layer)?;
        let mut parts: Vec<String> = Vec::new();
        if m.freeze.is_some() {
            parts.push("frozen".into());
        }
        if !m.remap.is_empty() {
            parts.push("remap".into());
        } else if m.speed != 1.0 {
            parts.push(format!("{:.0}%", m.speed * 100.0));
        }
        if m.reverse {
            parts.push("reversed".into());
        }
        if m.mode != LoopMode::Once {
            parts.push(m.mode.word().into());
        }
        if m.offset != Time::ZERO {
            let f = self.doc.anim().setup.fps.frame_at(m.offset);
            parts.push(format!("@{f}"));
        }
        Some(parts.join(" "))
    }

    /// The local time of `id` at document time `t` (helper for panels and tests).
    pub fn anim_local_at(&self, id: LayerId, t: Time) -> Time {
        local_time(&self.doc, self.doc.anim(), id, t)
    }
}
