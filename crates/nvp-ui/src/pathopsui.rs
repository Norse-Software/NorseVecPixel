//! The Vector menu's path operations that work on whole shapes: Expand Appearance, Convert to
//! Curves and the menu forms of Simplify (presets), Offset Path (joins, one side of an open
//! path) and Average Nodes. The geometry is in `nvp-vector/src/nodeops.rs`; node-level edits go
//! through `Ui::node_op`, so each is one undo step on the selected shape.
//!
//! All of this is destructive on purpose: there are no live compound
//! shapes yet.

use nvp_core::vector::{Extra, ExtraKind, FillRule, VectorData};
use nvp_core::{LayerId, LayerKind};
use nvp_vector as sv;

use crate::app::Ui;

/// How the corners of an offset are joined, as the menus and the API name it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JoinChoice {
    Round,
    Miter,
    Bevel,
}

impl JoinChoice {
    pub const ALL: [JoinChoice; 3] = [Self::Round, Self::Miter, Self::Bevel];

    pub fn id(self) -> &'static str {
        match self {
            Self::Round => "round",
            Self::Miter => "miter",
            Self::Bevel => "bevel",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|j| j.id() == id)
    }

    /// The geometry setting; `miter_limit` only matters for sharp corners.
    pub fn join(self, miter_limit: f32) -> sv::OffsetJoin {
        match self {
            Self::Round => sv::OffsetJoin::Round,
            Self::Miter => sv::OffsetJoin::Miter(miter_limit),
            Self::Bevel => sv::OffsetJoin::Bevel,
        }
    }
}

/// The separate shapes a shape's look is made of, bottom first: the main fill, the main
/// outline, then every visible Appearance entry. An outline becomes a filled shape of its own
/// (its alignment is not honoured: the line is expanded centred, as `expand_stroke` does).
/// Returns the pieces and how many outlines could not be expanded.
pub fn appearance_pieces(frame: &VectorData) -> (Vec<VectorData>, usize) {
    let base = || VectorData {
        paths: frame.paths.clone(),
        fill: None,
        stroke: None,
        fill_rule: frame.fill_rule,
        origin: frame.origin,
        extras: Vec::new(),
        global_fill: None,
        global_stroke: None,
        overprint: frame.overprint,
        repeater: None,
    };
    let mut pieces = Vec::new();
    let mut failed = 0;
    if let Some(paint) = &frame.fill {
        let mut d = base();
        d.fill = Some(paint.clone());
        d.global_fill = frame.global_fill;
        pieces.push(d);
    }
    let stroke_piece =
        |style: &nvp_core::StrokeStyle, paint: nvp_core::Paint| -> Option<VectorData> {
            let outlines = sv::expand_stroke(&frame.paths, style);
            if outlines.is_empty() {
                return None;
            }
            let mut d = base();
            d.paths = outlines;
            d.fill = Some(paint);
            d.fill_rule = FillRule::NonZero;
            Some(d)
        };
    if let Some(style) = &frame.stroke {
        match stroke_piece(style, style.paint.clone()) {
            Some(mut d) => {
                d.global_fill = frame.global_stroke;
                pieces.push(d);
            }
            None => failed += 1,
        }
    }
    for extra in frame.extras.iter().filter(|x| x.visible) {
        match &extra.kind {
            ExtraKind::Fill(paint) => {
                let mut d = base();
                d.fill = Some(Extra::faded(paint, extra.opacity));
                pieces.push(d);
            }
            ExtraKind::Stroke(style) => {
                let paint = Extra::faded(&style.paint, extra.opacity);
                match stroke_piece(style, paint) {
                    Some(d) => pieces.push(d),
                    None => failed += 1,
                }
            }
        }
    }
    (pieces, failed)
}

impl Ui {
    /// Expand Appearance: every fill and outline of the shape (the main ones and each entry of
    /// its Appearance list) becomes a filled shape of its own, stacked in the same order and
    /// grouped when there are several. One undo step.
    pub fn expand_appearance(&mut self, id: LayerId) -> Result<Vec<LayerId>, String> {
        let frame = self
            .shape_in_parent(id)
            .ok_or_else(|| "that is not a shape layer".to_string())?;
        if self.doc.layer(id).is_some_and(|l| l.locked) {
            return Err("the shape layer is locked".into());
        }
        let visible_extras = frame.extras.iter().filter(|x| x.visible).count();
        if frame.stroke.is_none() && visible_extras == 0 {
            return Err(
                "there is nothing to expand: the shape has only a fill (use Expand Stroke for an outline)"
                    .into(),
            );
        }
        let (pieces, failed) = appearance_pieces(&frame);
        if pieces.is_empty() {
            return Err("the shape has no fill or outline that can be expanded".into());
        }
        let name = self
            .doc
            .layer(id)
            .map(|l| format!("{} (expanded)", l.name))
            .unwrap_or_else(|| "Expanded".into());
        let group = (pieces.len() > 1).then_some(name.as_str());
        let made = self.replace_shapes(
            "Expand appearance",
            &[id],
            pieces.into_iter().map(|p| (p, 0)).collect(),
            group,
            None,
        )?;
        if failed > 0 {
            self.message = Some(format!(
                "Expand appearance: {failed} outline(s) could not be expanded and were left out"
            ));
        }
        Ok(made)
    }

    /// Menu form of `expand_appearance` for the selected shape.
    pub fn expand_appearance_selected(&mut self) {
        let Some(id) = self.selected.filter(|&id| self.doc.vector(id).is_some()) else {
            self.message = Some("Select a shape layer first".into());
            return;
        };
        if let Err(e) = self.expand_appearance(id) {
            self.message = Some(format!("Expand appearance: {e}"));
        }
    }

    /// Convert to Curves: text layers among the selected layers become shapes of their letters'
    /// outlines (one undo step each). Shapes are curves already and are skipped. Returns how
    /// many layers were converted.
    pub fn convert_to_curves(&mut self, ids: &[LayerId]) -> Result<usize, String> {
        if ids.is_empty() {
            return Err("select a text layer first".into());
        }
        let mut done = 0;
        let mut refused = 0;
        for &id in ids {
            if self.doc.text(id).is_some() {
                if self.text_to_shape(id) {
                    done += 1;
                } else {
                    refused += 1;
                }
            } else if self.doc.vector(id).is_none()
                && self
                    .doc
                    .layer(id)
                    .is_some_and(|l| l.kind != LayerKind::Group)
            {
                refused += 1;
            }
        }
        if done == 0 {
            Err(if refused > 0 {
                "only text can be converted (shapes are curves already)".into()
            } else {
                "the selected shapes are curves already".into()
            })
        } else {
            Ok(done)
        }
    }

    pub fn convert_to_curves_selected(&mut self) {
        let ids = self.selection();
        if let Err(e) = self.convert_to_curves(&ids) {
            self.message = Some(format!("Convert to curves: {e}"));
        }
    }

    /// Simplify with a named strength, on the selected nodes' paths (all paths when no node is
    /// selected). One undo step.
    pub fn simplify_preset(&mut self, preset: sv::SimplifyPreset) {
        self.node_op(
            sv::PathOp::SimplifyWith {
                tolerance: preset.tolerance(),
                corner_degrees: preset.corner_degrees(),
            },
            "Simplify path",
        );
    }

    /// Offset Path with the distance of the Node tool's options and a chosen join.
    pub fn offset_with_join(&mut self, join: JoinChoice) {
        let distance = self.node_opts.distance;
        if distance == 0.0 || !distance.is_finite() {
            self.message = Some(
                "Offset path: set a distance that is not zero in the Node tool options".into(),
            );
            return;
        }
        self.node_op(
            sv::PathOp::Offset {
                distance,
                join: join.join(4.0),
            },
            "Offset path",
        );
    }

    /// A copy of each open path moved sideways by the Node tool's distance (positive = left of
    /// the direction of travel on screen); the original stays.
    pub fn offset_open_one_side(&mut self, join: JoinChoice) {
        let distance = self.node_opts.distance;
        if distance == 0.0 || !distance.is_finite() {
            self.message = Some(
                "Offset path: set a distance that is not zero in the Node tool options".into(),
            );
            return;
        }
        self.node_op(
            sv::PathOp::OffsetSide {
                distance,
                join: join.join(4.0),
            },
            "Offset open path to one side",
        );
    }

    /// Moves the selected nodes to their mean position on the given axes.
    pub fn average_selected_nodes(&mut self, axis: sv::AverageAxis) {
        self.node_op(sv::PathOp::Average(axis), "Average nodes");
    }
}
