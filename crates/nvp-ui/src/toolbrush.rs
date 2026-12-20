//! Each brush-based tool keeps its own brush.
//!
//! The painting code reads one live brush (`Ui::brush`, `Ui::brush_style`, `Ui::brush_origin`).
//! That live brush belongs to one tool at a time: when the chosen tool changes to another tool
//! that paints with a brush, the outgoing tool's settings are put away and the incoming tool's
//! settings are taken out. The paint colour stays shared. Tools that do not paint with a brush
//! (Move, Marquee ...) leave the live brush with the last brush tool, so a menu or an agent
//! command that changes the live brush while such a tool is chosen changes that tool's brush.
//!
//! The swap is lazy: [`Ui::sync_tool_brush`] runs at the start of every frame, before the
//! options bar and the canvas, around every agent command and before a library brush is
//! picked, so every path that changes `Ui::tool` (tool column, keys, persona switches,
//! workspaces, the API) is covered without each one having to remember it.
//!
//! The per-tool brushes last for the session (they are not saved); a tool first chosen in a
//! session starts from the live brush of the tool before it.

use std::collections::HashMap;

use crate::app::Ui;
use crate::brushlib::BrushRef;
use crate::persona::Tool;

/// One tool's brush while another tool holds the live one.
#[derive(Clone, Debug)]
pub struct SavedBrush {
    pub brush: nvp_raster::Brush,
    pub style: nvp_raster::BrushStyle,
    pub origin: Option<BrushRef>,
}

/// The brushes of the brush tools that are not chosen now.
#[derive(Clone, Debug, Default)]
pub struct ToolBrushes {
    /// The tool the live brush belongs to (None until a brush tool is chosen).
    pub live_for: Option<Tool>,
    pub saved: HashMap<Tool, SavedBrush>,
}

/// The smallest diameter, in screen points, the first Liquify brush of a session gets.
pub const LIQUIFY_MIN_SCREEN: f32 = 70.0;

/// The radius (document pixels) the first Liquify brush of a session starts with: the brush it
/// takes over, but never smaller than `LIQUIFY_MIN_SCREEN` points across at `zoom` (screen
/// points per document pixel), and within the Size slider's range.
pub fn liquify_start_radius(radius: f32, zoom: f32) -> f32 {
    let zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    };
    radius
        .max(LIQUIFY_MIN_SCREEN / 2.0 / zoom)
        .clamp(2.0, 400.0)
}

/// Whether `tool` paints with the live brush (and so keeps a brush of its own).
pub fn uses_brush(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Brush
            | Tool::Eraser
            | Tool::CloneStamp
            | Tool::Heal
            | Tool::SpotHeal
            | Tool::Liquify
            | Tool::Dodge
            | Tool::Burn
            | Tool::Sponge
            | Tool::Smudge
            | Tool::BlurBrush
            | Tool::SharpenBrush
            | Tool::RedEye
            | Tool::ColourReplace
    )
}

impl Ui {
    /// Gives the live brush to the chosen tool if it paints with a brush and does not hold it
    /// yet. Cheap when nothing changed; safe to call any number of times.
    pub fn sync_tool_brush(&mut self) {
        let tool = self.tool;
        if !uses_brush(tool) || self.tool_brushes.live_for == Some(tool) {
            return;
        }
        // A stroke in progress keeps the brush it started with.
        if self.stroke.is_some() || self.mask_stroke.is_some() {
            return;
        }
        let Some(old) = self.tool_brushes.live_for.replace(tool) else {
            // The first brush tool of the session takes the live brush as it is.
            return;
        };
        let outgoing = SavedBrush {
            brush: self.brush,
            style: self.brush_style.clone(),
            origin: self.brush_origin.clone(),
        };
        let size = self.brush.radius;
        let first_time = !self.tool_brushes.saved.contains_key(&tool);
        if let Some(incoming) = self.tool_brushes.saved.remove(&tool) {
            let (color, erase) = (self.brush.color, self.brush.erase);
            self.brush = incoming.brush;
            self.brush.color = color;
            self.brush.erase = erase;
            self.brush_style = incoming.style;
            self.brush_origin = incoming.origin;
            self.mixer_carry = None;
        }
        if self.settings.link_brush_size {
            self.brush.radius = size;
        } else if tool == Tool::Liquify && first_time {
            // Liquify pushes whole areas: a paint brush's size is often too small to see an
            // effect when zoomed out, so the first Liquify brush of a session is at least
            // `LIQUIFY_MIN_SCREEN` points across on screen. Later changes are kept as they are.
            self.brush.radius = liquify_start_radius(self.brush.radius, self.view.zoom);
        }
        self.tool_brushes.saved.insert(old, outgoing);
    }

    /// The brush a brush tool will paint with (the live one for the tool that holds it).
    pub fn brush_of_tool(&self, tool: Tool) -> Option<nvp_raster::Brush> {
        if self.tool_brushes.live_for == Some(tool) {
            return Some(self.brush);
        }
        self.tool_brushes.saved.get(&tool).map(|s| s.brush)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::Action;

    fn pick(ui: &mut Ui, tool: Tool) {
        // The keymap path, as the B and E keys take it.
        ui.run_action(Action::Tool(tool));
        assert_eq!(ui.tool, tool, "the tool key picks {tool:?}");
        ui.sync_tool_brush();
    }

    fn pixel_ui() -> Ui {
        let mut ui = Ui::demo();
        crate::api::test_link(&mut ui);
        ui.api_dispatch("doc_new", serde_json::json!({"width": 120, "height": 80}))
            .expect("doc_new");
        ui.persona = crate::persona::Persona::Pixel;
        ui
    }

    #[test]
    fn the_first_liquify_brush_is_big_enough_to_see_when_zoomed_out() {
        let mut ui = pixel_ui();
        pick(&mut ui, Tool::Brush);
        ui.brush.radius = 22.5;
        ui.view.zoom = 0.2;
        pick(&mut ui, Tool::Liquify);
        // 70 points across at 20 %: a radius of 175 document pixels.
        assert!(
            (ui.brush.radius - 175.0).abs() < 1e-3,
            "{}",
            ui.brush.radius
        );
        // The paint brush keeps its size.
        pick(&mut ui, Tool::Brush);
        assert_eq!(ui.brush.radius, 22.5);
        // A size chosen for Liquify by hand is kept the next time, also when smaller.
        pick(&mut ui, Tool::Liquify);
        ui.brush.radius = 10.0;
        pick(&mut ui, Tool::Brush);
        pick(&mut ui, Tool::Liquify);
        assert_eq!(ui.brush.radius, 10.0);
        // Zoomed in, a big enough brush is taken over as it is.
        assert_eq!(liquify_start_radius(45.0, 2.0), 45.0);
        assert_eq!(liquify_start_radius(45.0, 0.01), 400.0);
        assert_eq!(liquify_start_radius(45.0, f32::NAN), 45.0);
    }

    #[test]
    fn the_eraser_size_does_not_change_the_brush() {
        let mut ui = pixel_ui();
        pick(&mut ui, Tool::Brush);
        ui.brush.radius = 6.0;
        ui.brush.hardness = 0.9;
        ui.brush.opacity = 0.7;
        ui.brush.flow = 0.5;
        ui.brush_style.spacing = 0.3;
        pick(&mut ui, Tool::Eraser);
        ui.brush.radius = 40.0;
        ui.brush.hardness = 0.1;
        ui.brush.opacity = 1.0;
        ui.brush.flow = 1.0;
        ui.brush_style.spacing = 0.05;
        ui.brush.color = [200, 10, 10];
        pick(&mut ui, Tool::Brush);
        assert_eq!(ui.brush.radius, 6.0, "the brush keeps its size");
        assert_eq!(ui.brush.hardness, 0.9);
        assert_eq!(ui.brush.opacity, 0.7);
        assert_eq!(ui.brush.flow, 0.5);
        assert_eq!(ui.brush_style.spacing, 0.3);
        assert_eq!(ui.brush.color, [200, 10, 10], "the colour is shared");
        pick(&mut ui, Tool::Eraser);
        assert_eq!(ui.brush.radius, 40.0, "the eraser keeps its own size");
        assert_eq!(ui.brush.hardness, 0.1);
        assert_eq!(ui.brush_style.spacing, 0.05);
    }

    #[test]
    fn a_tool_without_a_brush_in_between_changes_nothing() {
        let mut ui = pixel_ui();
        pick(&mut ui, Tool::Brush);
        ui.brush.radius = 6.0;
        pick(&mut ui, Tool::Eraser);
        ui.brush.radius = 40.0;
        // The Move tool keeps the eraser's brush live; a change now is the eraser's.
        ui.tool = Tool::Move;
        ui.sync_tool_brush();
        assert_eq!(ui.brush.radius, 40.0);
        pick(&mut ui, Tool::Brush);
        assert_eq!(ui.brush.radius, 6.0);
        assert_eq!(ui.brush_of_tool(Tool::Eraser).map(|b| b.radius), Some(40.0));
    }

    #[test]
    fn the_tool_column_and_a_persona_switch_also_swap() {
        let mut ui = pixel_ui();
        ui.tool = Tool::Brush; // as the tool column sets it
        ui.sync_tool_brush();
        ui.brush.radius = 5.0;
        ui.tool = Tool::CloneStamp;
        ui.sync_tool_brush();
        ui.brush.radius = 30.0;
        // Retouch tools have their own too.
        ui.tool = Tool::Dodge;
        ui.sync_tool_brush();
        ui.brush.radius = 12.0;
        // A persona switch to Vector and back: the first pixel tool comes back with its brush.
        ui.tool = Tool::Pen;
        ui.persona = crate::persona::Persona::Vector;
        ui.sync_tool_brush();
        ui.persona = crate::persona::Persona::Pixel;
        ui.api_dispatch("tool_set", serde_json::json!({"tool": "Brush"}))
            .expect("tool_set");
        assert_eq!(ui.brush.radius, 5.0, "the API's tool_set swaps as well");
        ui.tool = Tool::CloneStamp;
        ui.sync_tool_brush();
        assert_eq!(ui.brush.radius, 30.0);
        ui.tool = Tool::Dodge;
        ui.sync_tool_brush();
        assert_eq!(ui.brush.radius, 12.0);
    }

    #[test]
    fn link_brush_size_makes_the_tools_share_the_size_only() {
        let mut ui = pixel_ui();
        ui.settings.link_brush_size = true;
        pick(&mut ui, Tool::Brush);
        ui.brush.radius = 6.0;
        ui.brush.hardness = 0.9;
        pick(&mut ui, Tool::Eraser);
        ui.brush.hardness = 0.2;
        assert_eq!(ui.brush.radius, 6.0, "the eraser takes the brush size");
        ui.brush.radius = 40.0;
        pick(&mut ui, Tool::Brush);
        assert_eq!(ui.brush.radius, 40.0, "and the brush takes the eraser's");
        assert_eq!(ui.brush.hardness, 0.9, "the rest stays each tool's own");
    }

    #[test]
    fn a_library_brush_is_picked_for_the_current_tool_only() {
        let mut ui = pixel_ui();
        pick(&mut ui, Tool::Brush);
        ui.brush.radius = 3.0;
        pick(&mut ui, Tool::Eraser);
        ui.select_brush(BrushRef::Builtin(1));
        let eraser = ui.brush;
        assert_eq!(ui.brush_origin, Some(BrushRef::Builtin(1)));
        pick(&mut ui, Tool::Brush);
        assert_eq!(ui.brush.radius, 3.0);
        assert_ne!(ui.brush_origin, Some(BrushRef::Builtin(1)));
        pick(&mut ui, Tool::Eraser);
        assert_eq!(ui.brush.radius, eraser.radius);
        assert_eq!(ui.brush_origin, Some(BrushRef::Builtin(1)));
    }

    #[test]
    fn strokes_undo_as_before_and_pen_settings_stay_global() {
        let mut ui = pixel_ui();
        ui.settings.pen_size = true;
        let soft = crate::pencurve::PressureCurve::from_power(1.7);
        ui.settings.pen_size_curve = soft.clone();
        let layer = ui
            .api_dispatch("layer_add_pixel", serde_json::json!({"name": "Paint"}))
            .expect("layer")
            .value["layer"]
            .as_u64()
            .expect("id");
        pick(&mut ui, Tool::Brush);
        ui.brush.radius = 4.0;
        ui.api_dispatch(
            "paint_stroke",
            serde_json::json!({"layer": layer, "points": [10, 10, 60, 10], "use_brush": true}),
        )
        .expect("brush stroke");
        pick(&mut ui, Tool::Eraser);
        ui.brush.radius = 20.0;
        let steps = ui.history.len();
        ui.undo();
        assert_eq!(ui.history.len() + 1, steps, "the stroke is one undo step");
        ui.redo();
        assert_eq!(ui.history.len(), steps);
        assert!(ui.settings.pen_size && ui.settings.pen_size_curve == soft);
        pick(&mut ui, Tool::Brush);
        assert_eq!(ui.brush.radius, 4.0);
        assert!(ui.settings.pen_size && ui.settings.pen_size_curve == soft);
    }
}
