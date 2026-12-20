//! Imposed output: the pages of the file were written as forms (`Ctx::form_mode`); here the
//! printer sheets that place them are written.

use nvp_core::{Imposition, impose};
use pdf_writer::{Content, Finish, Name, Rect as PdfRect, Ref};

use crate::Ctx;

/// Writes one page object per sheet side and returns them in order.
pub(crate) fn write_sheets(ctx: &mut Ctx, tree: Ref, imp: &Imposition) -> Vec<Ref> {
    let imp = imp.sanitized();
    let forms = ctx.forms.clone();
    let cw = forms.iter().fold(1.0f32, |m, f| m.max(f.1));
    let ch = forms.iter().fold(1.0f32, |m, f| m.max(f.2));
    let (sw, sh) = (2.0 * cw + imp.gap, ch);
    let sides = impose(forms.len(), imp.kind);
    let mut out = Vec::new();
    for side in sides {
        let mut c = Content::new();
        let mut used: Vec<usize> = Vec::new();
        for (slot, page) in [(0.0, side.left), (cw + imp.gap, side.right)] {
            let Some(i) = page else { continue };
            let Some(&(_, w, h)) = forms.get(i) else {
                continue;
            };
            // The page sits in its slot, centred (pages may differ in size).
            let (x, y) = (slot + (cw - w) / 2.0, (ch - h) / 2.0);
            c.save_state();
            c.transform([1.0, 0.0, 0.0, 1.0, x, y]);
            c.x_object(Name(format!("Fm{i}").as_bytes()));
            c.restore_state();
            used.push(i);
        }
        if imp.fold_marks {
            let mid = cw + imp.gap / 2.0;
            c.save_state();
            c.set_line_width(0.25).set_stroke_gray(0.0);
            c.move_to(mid, 0.0).line_to(mid, 6.0).stroke();
            c.move_to(mid, sh).line_to(mid, sh - 6.0).stroke();
            c.restore_state();
        }
        let content_id = ctx.refs.next();
        let page_id = ctx.refs.next();
        ctx.pdf.stream(content_id, &c.finish());
        let mut page = ctx.pdf.page(page_id);
        page.parent(tree)
            .media_box(PdfRect::new(0.0, 0.0, sw, sh))
            .contents(content_id);
        let mut res = page.resources();
        let mut x = res.x_objects();
        for i in used {
            x.pair(Name(format!("Fm{i}").as_bytes()), forms[i].0);
        }
        x.finish();
        res.finish();
        page.finish();
        out.push(page_id);
    }
    out
}
