//! Undo and redo in the right order. Many controls change the document LIVE and record one
//! undo step only when the drag, the colour pick or the typed value ends (layer effects,
//! filters, adjustments, fill layers, blend options, the Transform panel, shapes, tables,
//! picture frames ...), and a text being edited is one undo step only when editing ends. A
//! Ctrl+Z (or Edit > Undo) that came while such a change was still waiting used to undo the
//! newest step IN the history, an older change, often of another layer, and leave the newer
//! change in place. Here every waiting change is recorded first, and a text being edited
//! takes back its own changes before anything in the history.

use crate::app::Ui;

impl Ui {
    /// Records every live change still waiting to become an undo step, each as its own step
    /// (nothing is recorded for a change that came back to where it started).
    pub(crate) fn commit_live_edits(&mut self) {
        self.end_text_colour();
        self.commit_fx_edit();
        self.commit_filter_edit();
        self.commit_adj_edit();
        self.finish_fill_edit();
        self.finish_blend_edit();
        self.commit_xform_edit();
        self.commit_wrap_edit();
        if let Some((page, margins, bleed)) = self.page_draft.take() {
            self.set_page_setup(page, margins, bleed);
        }
        self.export_settle(false);
        if !self.vector_edit.is_empty() {
            self.commit_vector_edit("Edit shape");
        }
        self.commit_table_edit();
        self.commit_image_edit();
        if self.flare_drag.is_some() {
            self.finish_flare_drag();
        }
    }

    /// Whether the pointer is in the middle of drawing or dragging on the canvas. Undo waits
    /// until it is let go: the gesture records its own step at the end, and taking steps back
    /// under it would leave its live changes outside the history.
    pub(crate) fn canvas_gesture_running(&self) -> bool {
        self.stroke.is_some()
            || self.mask_stroke.is_some()
            || self.move_drag.is_some()
            || self.grad_drag.is_some()
            || self.fill_grad_drag.is_some()
            || self.flare_drag.is_some()
            || self.shape_drag.is_some()
            || self.frame_drag.is_some()
            || self.image_drag.is_some()
            || self.table_drag.is_some()
            || self.node_dragging
            || self.artboard_drag.is_some()
            || self.guide_drag.is_some()
            || self.slice_drag.is_some()
            || self.crop_drag.is_some()
            || self.warp_drag.is_some()
            || self.marquee_drag.is_some()
            || self.layer_drag.is_some()
            || self.quick_mask_stroking()
    }

    /// Undo while a text is being edited: its own changes first, newest first. Returns false
    /// when it has nothing left to take back; the editing is then finished (nothing to
    /// record) so the history can go on.
    pub(crate) fn undo_in_text_session(&mut self) -> bool {
        let Some(s) = &self.text_session else {
            return false;
        };
        if s.can_undo() {
            self.text_edit(crate::textui::EditOp::Undo);
            return true;
        }
        // Nothing changed in this editing (every change is an undo step of it), so finishing
        // records nothing and Undo goes on to the history.
        self.finish_text(true);
        false
    }

    /// Redo while a text is being edited: its own undone changes. A redo of the history would
    /// put an older change on top of the text's newer ones, so it waits until editing ends.
    pub(crate) fn redo_in_text_session(&mut self) -> bool {
        let Some(s) = &self.text_session else {
            return false;
        };
        if s.can_redo() {
            self.text_edit(crate::textui::EditOp::Redo);
            return true;
        }
        if s.can_undo() {
            // Changes of this editing are newer than anything the history could redo.
            return true;
        }
        self.finish_text(true);
        false
    }
}
