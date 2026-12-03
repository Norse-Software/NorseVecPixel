//! Markers that are arrowheads: `marker-start` / `marker-end` whose marker is ONE simple shape
//! sized by the stroke width (`markerUnits="strokeWidth"`) and placed with its tip, its base or
//! its middle on the end point. The shapes that map onto a Vecpixel arrowhead
//! (`StrokeOpts::arrow_start/end`):
//!
//! * a filled triangle pointing out of the line (polygon or straight path), about as long as it
//!   is wide -> Triangle;
//! * an open "V" (polyline or open straight path of three points, `fill="none"`, a stroke)
//!   pointing out of the line, about as long as it is wide, its stroke about as thick as
//!   Vecpixel draws the arms (a fifth of the length, at least the line width) -> Open;
//! * a filled circle (or an ellipse with equal radii) -> Circle;
//! * a filled square (`<rect>` without rounded corners, or four corners) -> Square;
//! * a filled diamond (four corners on the axis and across it, as wide as long) -> Diamond.
//!
//! Turned shapes need `orient="auto"` or `"auto-start-reverse"`; a circle centred on the end
//! point may have any `orient` (it looks the same turned). `marker-mid` maps when the line has
//! no vertex in its middle (a `<line>`, two points, or a path of one straight or curved
//! segment): it draws nothing then. Any other marker content, `marker-mid` on a line with
//! corners, a `paint-order` or a style sheet that might set markers (selectors cannot be
//! evaluated here) keep usvg's expansion into separate shapes.
//!
//! Only the XML is read here; the colour of the line is checked later on the usvg path (a
//! marker painted with `context-stroke`, or with the line's own colour, maps).

use nvp_core::{ArrowPlace, ArrowShape};
use roxmltree::{Document, Node};

/// How a marker is painted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MarkerFill {
    /// `context-stroke`: the line's own colour.
    Context,
    Colour([u8; 3]),
}

/// One arrowhead found in a marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MarkerArrow {
    pub shape: ArrowShape,
    /// `Arrow::scale`: the length in stroke widths divided by four.
    pub scale: f32,
    pub place: ArrowPlace,
    pub fill: MarkerFill,
}

/// The arrowheads of one line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct MarkerArrows {
    pub start: Option<MarkerArrow>,
    pub end: Option<MarkerArrow>,
}

/// A presentation property of `n` itself: the `style` declaration wins over the attribute.
fn own_property<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    if let Some(style) = n.attribute("style") {
        for decl in style.split(';') {
            if let Some((k, v)) = decl.split_once(':')
                && k.trim() == name
            {
                return Some(v.trim());
            }
        }
    }
    n.attribute(name).map(str::trim)
}

/// A property of `n` or the nearest ancestor that sets it (markers are inherited).
fn inherited<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.ancestors()
        .filter(Node::is_element)
        .find_map(|a| own_property(a, name))
}

fn url_id(v: &str) -> Option<&str> {
    let v = v.trim();
    let inner = v.strip_prefix("url(")?.strip_suffix(')')?.trim();
    let inner = inner.trim_matches(|c| c == '"' || c == '\'');
    inner.strip_prefix('#')
}

/// Whether the drawing has a style sheet (its rules could set markers we cannot see).
pub(crate) fn has_style_sheet(doc: &Document) -> bool {
    doc.descendants()
        .any(|n| n.is_element() && n.tag_name().name() == "style")
}

/// Whether the line `n` has no vertex between its two ends (so `marker-mid` draws nothing).
fn has_no_middle(n: Node) -> bool {
    match n.tag_name().name() {
        "line" => true,
        "polyline" => n
            .attribute("points")
            .is_some_and(|p| svgtypes::PointsParser::from(p).count() <= 2),
        "path" => {
            let Some(d) = n.attribute("d") else {
                return false;
            };
            let (mut moves, mut drawn) = (0, 0);
            for seg in svgtypes::PathParser::from(d) {
                match seg {
                    Ok(svgtypes::PathSegment::MoveTo { .. }) => moves += 1,
                    // usvg turns an arc into several curves, which might get mid markers.
                    Ok(
                        svgtypes::PathSegment::ClosePath { .. }
                        | svgtypes::PathSegment::EllipticalArc { .. },
                    )
                    | Err(_) => return false,
                    Ok(_) => drawn += 1,
                }
                if moves > 1 || drawn > 1 {
                    return false;
                }
            }
            moves == 1 && drawn == 1
        }
        _ => false,
    }
}

/// What markers `n` carries: `None` = none that draw anything, `Some(Err(()))` = markers that
/// do not map, `Some(Ok(arrows))` = arrowheads.
pub(crate) fn arrows_of(doc: &Document, n: Node, sheet: bool) -> Option<Result<MarkerArrows, ()>> {
    if !matches!(
        n.tag_name().name(),
        "path" | "line" | "polyline" | "polygon"
    ) {
        return None;
    }
    let shorthand = inherited(n, "marker");
    let get = |name: &str| {
        inherited(n, name)
            .or(shorthand)
            .filter(|v| *v != "none")
            .map(|v| url_id(v).ok_or(()))
    };
    let (start, mid, end) = (get("marker-start"), get("marker-mid"), get("marker-end"));
    if start.is_none() && mid.is_none() && end.is_none() {
        // A style sheet may still give it markers; usvg expands them then.
        return None;
    }
    if sheet
        || (mid.is_some() && !has_no_middle(n))
        || n.tag_name().name() == "polygon"
        || inherited(n, "paint-order").is_some_and(|v| v != "normal")
    {
        return Some(Err(()));
    }
    if start.is_none() && end.is_none() {
        // Only a mid marker, which draws nothing on this line.
        return None;
    }
    let find = |r: Option<Result<&str, ()>>, at_start: bool| -> Result<Option<MarkerArrow>, ()> {
        match r {
            None => Ok(None),
            Some(Err(())) => Err(()),
            Some(Ok(id)) => {
                let m = doc
                    .descendants()
                    .find(|e| e.is_element() && e.attribute("id") == Some(id))
                    .ok_or(())?;
                classify(m, at_start).map(Some).ok_or(())
            }
        }
    };
    let arrows = (|| {
        Ok(MarkerArrows {
            start: find(start, true)?,
            end: find(end, false)?,
        })
    })();
    Some(arrows)
}

fn number(n: Node, name: &str, default: f64) -> Option<f64> {
    match n.attribute(name) {
        None => Some(default),
        Some(v) => v.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
    }
}

/// A length attribute or property in plain user units (no percentages, no units but `px`).
fn length(n: Node, name: &str, default: f64) -> Option<f64> {
    match own_property(n, name) {
        None => Some(default),
        Some(v) => v
            .trim_end_matches("px")
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite()),
    }
}

/// How the marker turns with the line.
#[derive(Clone, Copy, PartialEq)]
enum Orient {
    /// Along the line (`auto`), or out of the line at the start (`auto-start-reverse`).
    Along { reverse: bool },
    /// A fixed angle.
    Fixed,
}

/// The paint of a marker shape (`default_black`: an unset fill is black).
fn paint_of(v: Option<&str>, default_black: bool) -> Option<MarkerFill> {
    match v {
        None if default_black => Some(MarkerFill::Colour([0, 0, 0])),
        None => None,
        Some("context-stroke") => Some(MarkerFill::Context),
        Some(v) => {
            let c: svgtypes::Color = v.parse().ok()?;
            (c.alpha == 255).then_some(MarkerFill::Colour([c.red, c.green, c.blue]))
        }
    }
}

/// What a marker draws, in marker units: the shape, its extent along x (`x0 < x1`), the middle
/// across (`cy`), its height and, for pointed shapes, whether the point is at `x1`.
struct Drawn {
    shape: ArrowShape,
    x0: f64,
    x1: f64,
    cy: f64,
    height: f64,
    /// For Triangle and Open: true = pointing towards +x.
    points_up_x: bool,
    fill: MarkerFill,
    /// The stroke width of an open arrow (marker units).
    stroke: f64,
}

/// The arrowhead a `<marker>` element draws, or `None` when it is not one we can keep.
fn classify(m: Node, at_start: bool) -> Option<MarkerArrow> {
    if m.tag_name().name() != "marker" {
        return None;
    }
    if m.attribute("markerUnits")
        .is_some_and(|u| u.trim() != "strokeWidth")
    {
        return None;
    }
    let orient = match m.attribute("orient").map(str::trim) {
        Some("auto") => Orient::Along { reverse: false },
        Some("auto-start-reverse") => Orient::Along { reverse: at_start },
        _ => Orient::Fixed,
    };
    let (mw, mh) = (
        number(m, "markerWidth", 3.0)?,
        number(m, "markerHeight", 3.0)?,
    );
    // Marker units -> stroke widths.
    let scale = match m.attribute("viewBox") {
        None => 1.0,
        Some(vb) => {
            let v: Vec<f64> = vb
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(|s| s.parse::<f64>().ok())
                .collect::<Option<Vec<_>>>()?;
            let [_, _, vw, vh] = v[..] else { return None };
            if !(vw > 0.0 && vh > 0.0) {
                return None;
            }
            let (sx, sy) = (mw / vw, mh / vh);
            match m.attribute("preserveAspectRatio").map(str::trim) {
                None => sx.min(sy),
                Some(p) if p.ends_with("slice") => sx.max(sy),
                Some("none") if (sx - sy).abs() <= 0.01 * sx.max(sy) => sx,
                Some("none") => return None,
                Some(_) => sx.min(sy),
            }
        }
    };
    let (rx, ry) = (number(m, "refX", 0.0)?, number(m, "refY", 0.0)?);
    let mut drawn = m
        .children()
        .filter(|c| c.is_element() && !matches!(c.tag_name().name(), "title" | "desc"));
    let shape = drawn.next()?;
    if drawn.next().is_some() || shape.attribute("transform").is_some() {
        return None;
    }
    if own_property(shape, "opacity").is_some()
        || own_property(shape, "fill-opacity").is_some()
        || own_property(shape, "stroke-opacity").is_some()
        || own_property(shape, "visibility").is_some()
        || own_property(shape, "display").is_some()
        || own_property(shape, "stroke-dasharray").is_some_and(|d| d != "none")
    {
        return None;
    }
    let d = drawn_shape(m, shape)?;
    let len = d.x1 - d.x0;
    if len <= 1e-9 || d.height <= 1e-9 || (d.cy - ry).abs() > 0.05 * d.height {
        return None;
    }
    // Vecpixel's heads are as wide as they are long (a triangle may be a little off).
    let ratio = d.height / len;
    let ratio_ok = match d.shape {
        ArrowShape::Triangle | ArrowShape::Open => (0.75..=1.34).contains(&ratio),
        _ => (0.9..=1.11).contains(&ratio),
    };
    if !ratio_ok {
        return None;
    }
    let mid = (d.x0 + d.x1) / 2.0;
    let place = match orient {
        // A circle centred on the end looks the same at any angle.
        Orient::Fixed => {
            if d.shape == ArrowShape::Circle && (rx - mid).abs() <= 0.1 * len {
                ArrowPlace::Centre
            } else {
                return None;
            }
        }
        Orient::Along { reverse } => {
            // In marker units +x runs along the line (towards its end); the head's outside
            // ("out of the line") is +x at the end and -x at the start, unless reversed.
            let out_is_plus = !at_start ^ reverse;
            if matches!(d.shape, ArrowShape::Triangle | ArrowShape::Open)
                && d.points_up_x != out_is_plus
            {
                return None;
            }
            let (outer, inner) = if out_is_plus {
                (d.x1, d.x0)
            } else {
                (d.x0, d.x1)
            };
            if (rx - outer).abs() <= 0.1 * len {
                ArrowPlace::Tip
            } else if (rx - inner).abs() <= 0.1 * len {
                ArrowPlace::Base
            } else if (rx - mid).abs() <= 0.1 * len {
                ArrowPlace::Centre
            } else {
                return None;
            }
        }
    };
    let arrow_scale = (len * scale / 4.0) as f32;
    if !(0.1..=10.0).contains(&arrow_scale) {
        return None;
    }
    if d.shape == ArrowShape::Open {
        // Vecpixel draws the arms `max(size / 5, line width)` thick (in stroke widths).
        let theirs = d.stroke * scale;
        let ours = (len * scale * 0.2).max(1.0);
        if !(0.6..=1.7).contains(&(theirs / ours)) {
            return None;
        }
    }
    Some(MarkerArrow {
        shape: d.shape,
        scale: arrow_scale,
        place,
        fill: d.fill,
    })
}

/// The simple shape `shape` (the one child of marker `m`) draws, if it is one.
fn drawn_shape(m: Node, shape: Node) -> Option<Drawn> {
    let fill_v = own_property(shape, "fill").or_else(|| own_property(m, "fill"));
    let stroke_v = own_property(shape, "stroke").or_else(|| own_property(m, "stroke"));
    let stroked = stroke_v.is_some_and(|s| s != "none");
    // A filled head has no outline of its own.
    let filled = || (!stroked).then(|| paint_of(fill_v, true)).flatten();
    let tag = shape.tag_name().name();
    match tag {
        "circle" | "ellipse" => {
            let (cx, cy) = (length(shape, "cx", 0.0)?, length(shape, "cy", 0.0)?);
            let (rx, ry) = if tag == "circle" {
                let r = length(shape, "r", 0.0)?;
                (r, r)
            } else {
                (length(shape, "rx", 0.0)?, length(shape, "ry", 0.0)?)
            };
            if !(rx > 0.0 && ry > 0.0) || (rx - ry).abs() > 0.02 * rx.max(ry) {
                return None;
            }
            return Some(Drawn {
                shape: ArrowShape::Circle,
                x0: cx - rx,
                x1: cx + rx,
                cy,
                height: 2.0 * ry,
                points_up_x: true,
                fill: filled()?,
                stroke: 0.0,
            });
        }
        "rect" => {
            if shape.attribute("rx").is_some() || shape.attribute("ry").is_some() {
                return None;
            }
            let (x, y) = (length(shape, "x", 0.0)?, length(shape, "y", 0.0)?);
            let (w, h) = (length(shape, "width", 0.0)?, length(shape, "height", 0.0)?);
            return Some(Drawn {
                shape: ArrowShape::Square,
                x0: x,
                x1: x + w,
                cy: y + h / 2.0,
                height: h,
                points_up_x: true,
                fill: filled()?,
                stroke: 0.0,
            });
        }
        _ => {}
    }
    let (pts, closed) = points_of(shape)?;
    if fill_v == Some("none") {
        // An open "V": stroked, not filled, not closed.
        if pts.len() != 3 || !stroked || closed {
            return None;
        }
        let w = length(shape, "stroke-width", 1.0).filter(|w| *w > 0.0)?;
        let (a, tip, c) = (pts[0], pts[1], pts[2]);
        let (len, width) = ((tip.0 - (a.0 + c.0) / 2.0).abs(), (a.1 - c.1).abs());
        if len <= 1e-9 || (a.0 - c.0).abs() > 0.05 * len {
            return None;
        }
        // Centred across on the point.
        if ((a.1 + c.1) / 2.0 - tip.1).abs() > 0.05 * width {
            return None;
        }
        let base = (a.0 + c.0) / 2.0;
        return Some(Drawn {
            shape: ArrowShape::Open,
            x0: base.min(tip.0),
            x1: base.max(tip.0),
            cy: tip.1,
            height: width,
            points_up_x: tip.0 > base,
            fill: paint_of(stroke_v, false)?,
            stroke: w,
        });
    }
    let fill = filled()?;
    match pts[..] {
        [a, b, c] => {
            // The tip is the corner away from the other two, which share an x and sit evenly
            // about it.
            for (tip, p, q) in [(a, b, c), (b, a, c), (c, a, b)] {
                let len = (tip.0 - (p.0 + q.0) / 2.0).abs();
                let width = (p.1 - q.1).abs();
                if len <= 1e-9 || width <= 1e-9 {
                    continue;
                }
                let even = (p.0 - q.0).abs() <= 0.05 * len
                    && ((p.1 + q.1) / 2.0 - tip.1).abs() <= 0.05 * width;
                if even {
                    let base = (p.0 + q.0) / 2.0;
                    return Some(Drawn {
                        shape: ArrowShape::Triangle,
                        x0: base.min(tip.0),
                        x1: base.max(tip.0),
                        cy: tip.1,
                        height: width,
                        points_up_x: tip.0 > base,
                        fill,
                        stroke: 0.0,
                    });
                }
            }
            None
        }
        [_, _, _, _] => four_corners(&pts, fill),
        _ => None,
    }
}

/// A square (four box corners) or a diamond (the middles of the four sides of its box).
fn four_corners(pts: &[(f64, f64)], fill: MarkerFill) -> Option<Drawn> {
    let (x0, x1) = pts
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p.0), h.max(p.0)));
    let (y0, y1) = pts
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p.1), h.max(p.1)));
    let (w, h) = (x1 - x0, y1 - y0);
    if w <= 1e-9 || h <= 1e-9 {
        return None;
    }
    let near = |a: f64, b: f64, of: f64| (a - b).abs() <= 0.03 * of;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    // Which of the four places each point is; all four must be taken.
    let slot = |p: &(f64, f64), diamond: bool| -> Option<usize> {
        if diamond {
            if near(p.1, cy, h) && (near(p.0, x0, w) || near(p.0, x1, w)) {
                Some(usize::from(p.0 > cx))
            } else if near(p.0, cx, w) && (near(p.1, y0, h) || near(p.1, y1, h)) {
                Some(2 + usize::from(p.1 > cy))
            } else {
                None
            }
        } else if (near(p.0, x0, w) || near(p.0, x1, w)) && (near(p.1, y0, h) || near(p.1, y1, h)) {
            Some(usize::from(p.0 > cx) + 2 * usize::from(p.1 > cy))
        } else {
            None
        }
    };
    for (diamond, shape) in [(false, ArrowShape::Square), (true, ArrowShape::Diamond)] {
        let mut seen = [false; 4];
        let all = pts.iter().all(|p| {
            slot(p, diamond).is_some_and(|k| {
                let fresh = !seen[k];
                seen[k] = true;
                fresh
            })
        });
        if all {
            return Some(Drawn {
                shape,
                x0,
                x1,
                cy,
                height: h,
                points_up_x: true,
                fill,
                stroke: 0.0,
            });
        }
    }
    None
}

/// The corners of a polygon, polyline or path made of straight lines only (the closing repeat
/// of the first corner dropped) and whether the outline is closed (`z`, or a polygon).
fn points_of(shape: Node) -> Option<(Vec<(f64, f64)>, bool)> {
    let (mut pts, closed): (Vec<(f64, f64)>, bool) = match shape.tag_name().name() {
        "polygon" => (
            svgtypes::PointsParser::from(shape.attribute("points")?)
                .take(9)
                .collect(),
            true,
        ),
        "polyline" => (
            svgtypes::PointsParser::from(shape.attribute("points")?)
                .take(9)
                .collect(),
            false,
        ),
        "path" => {
            let mut v = Vec::new();
            let mut moves = 0;
            let mut closed = false;
            for seg in svgtypes::SimplifyingPathParser::from(shape.attribute("d")?) {
                if closed {
                    return None;
                }
                match seg.ok()? {
                    svgtypes::SimplePathSegment::MoveTo { x, y } => {
                        moves += 1;
                        v.push((x, y));
                    }
                    svgtypes::SimplePathSegment::LineTo { x, y } => v.push((x, y)),
                    svgtypes::SimplePathSegment::ClosePath => closed = true,
                    _ => return None,
                }
                if moves > 1 || v.len() > 8 {
                    return None;
                }
            }
            (v, closed)
        }
        _ => return None,
    };
    if pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    if pts.len() > 8 || pts.iter().any(|p| !(p.0.is_finite() && p.1.is_finite())) {
        return None;
    }
    Some((pts, closed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrows(svg: &str) -> Option<Result<MarkerArrows, ()>> {
        let doc = Document::parse(svg).unwrap();
        let sheet = has_style_sheet(&doc);
        let n = doc
            .descendants()
            .find(|n| n.attribute("id") == Some("line"))
            .unwrap();
        arrows_of(&doc, n, sheet)
    }

    const DEFS: &str = r##"<defs>
      <marker id="tri" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="4" markerHeight="4" orient="auto-start-reverse"><path d="M 0 0 L 10 5 L 0 10 z" fill="context-stroke"/></marker>
      <marker id="back" viewBox="0 0 10 10" refX="0" refY="5" markerWidth="4" markerHeight="4" orient="auto"><polygon points="10,0 0,5 10,10" fill="#ff0000"/></marker>
      <marker id="dot" viewBox="0 0 10 10" refX="5" refY="5" orient="auto"><circle cx="5" cy="5" r="5"/></marker>
      <marker id="dotfixed" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="2" markerHeight="2"><circle cx="5" cy="5" r="5" fill="context-stroke"/></marker>
      <marker id="box" viewBox="0 0 10 10" refX="0" refY="5" markerWidth="3" markerHeight="3" orient="auto"><rect width="10" height="10" fill="context-stroke"/></marker>
      <marker id="dia" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="4" markerHeight="4" orient="auto"><path d="M0 5L5 0L10 5L5 10z"/></marker>
      <marker id="vee" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="4" markerHeight="4" orient="auto-start-reverse"><polyline points="1,1 9,5 1,9" fill="none" stroke="context-stroke" stroke-width="2"/></marker>
      <marker id="thinvee" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="4" markerHeight="4" orient="auto"><polyline points="1,1 9,5 1,9" fill="none" stroke="#000" stroke-width="0.2"/></marker>
      <marker id="round" viewBox="0 0 10 10" refX="5" refY="5" orient="auto"><rect width="10" height="10" rx="2"/></marker>
      <marker id="oval" viewBox="0 0 10 10" refX="5" refY="5" orient="auto"><ellipse cx="5" cy="5" rx="5" ry="2"/></marker>
      <marker id="thin" viewBox="0 0 30 10" refX="30" refY="5" markerWidth="12" markerHeight="4" orient="auto"><path d="M0 0L30 5L0 10z"/></marker>
      <marker id="fixed" viewBox="0 0 10 10" refX="10" refY="5" orient="45"><path d="M0 0L10 5L0 10z"/></marker>
    </defs>"##;

    fn doc(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{DEFS}{body}</svg>"#)
    }

    #[test]
    fn filled_triangles_along_the_line_map_onto_arrowheads() {
        let a = arrows(&doc(
            r##"<path id="line" d="M0 0L50 0" stroke="#000" marker-start="url(#tri)" marker-end="url(#tri)"/>"##,
        ))
        .unwrap()
        .unwrap();
        let e = a.end.unwrap();
        assert_eq!(e.shape, ArrowShape::Triangle);
        assert_eq!(e.place, ArrowPlace::Tip);
        assert_eq!(e.fill, MarkerFill::Context);
        assert!((e.scale - 1.0).abs() < 1e-6, "4 stroke widths long: {e:?}");
        assert_eq!(a.start.map(|s| s.place), Some(ArrowPlace::Tip));
        // A start marker drawn pointing backwards with plain `auto` (so it points out of the
        // line), its tip on the end point, set on the group around the line.
        let b = arrows(&doc(
            r##"<g marker-start="url(#back)"><path id="line" d="M0 0L50 0" stroke="red"/></g>"##,
        ))
        .unwrap()
        .unwrap();
        let s = b.start.unwrap();
        assert_eq!(s.place, ArrowPlace::Tip, "{s:?}");
        assert_eq!(s.fill, MarkerFill::Colour([255, 0, 0]));
    }

    #[test]
    fn circles_squares_diamonds_and_open_arrows_map_too() {
        let one = |marker: &str| {
            arrows(&doc(&format!(
                r##"<path id="line" d="M0 0L50 0" stroke="#000" marker-end="url(#{marker})"/>"##
            )))
            .unwrap()
            .unwrap()
            .end
            .unwrap()
        };
        let dot = one("dot");
        assert_eq!(
            (dot.shape, dot.place),
            (ArrowShape::Circle, ArrowPlace::Centre)
        );
        assert_eq!(dot.fill, MarkerFill::Colour([0, 0, 0]));
        // Default marker size 3 on a 10 unit box: 3 stroke widths across.
        assert!((dot.scale - 0.75).abs() < 1e-6, "{dot:?}");
        let fixed = one("dotfixed");
        assert_eq!(
            (fixed.shape, fixed.place),
            (ArrowShape::Circle, ArrowPlace::Centre)
        );
        let sq = one("box");
        assert_eq!((sq.shape, sq.place), (ArrowShape::Square, ArrowPlace::Base));
        let di = one("dia");
        assert_eq!((di.shape, di.place), (ArrowShape::Diamond, ArrowPlace::Tip));
        let v = one("vee");
        assert_eq!((v.shape, v.place), (ArrowShape::Open, ArrowPlace::Tip));
        assert!((v.scale - 0.8).abs() < 1e-5, "{v:?}");
        // The same open arrow at the start (auto-start-reverse turns it out of the line).
        let a = arrows(&doc(
            r##"<line id="line" x2="50" stroke="#000" marker-start="url(#vee)" marker-mid="url(#tri)"/>"##,
        ))
        .unwrap()
        .unwrap();
        assert_eq!(a.start.map(|s| s.shape), Some(ArrowShape::Open));
        // A mid marker on a line without a middle vertex draws nothing.
        let mid_only = arrows(&doc(
            r##"<path id="line" d="M0 0C10 10 20 10 30 0" stroke="#000" marker-mid="url(#dot)"/>"##,
        ));
        assert_eq!(mid_only, None);
    }

    #[test]
    fn other_markers_stay_shapes() {
        for (body, what) in [
            (
                r##"<path id="line" d="M0 0L9 9" marker-end="url(#thin)"/>"##,
                "long thin",
            ),
            (
                r##"<path id="line" d="M0 0L9 9" marker-end="url(#fixed)"/>"##,
                "fixed angle",
            ),
            (
                r##"<path id="line" d="M0 0L9 9" marker-end="url(#back)"/>"##,
                "points back at the end",
            ),
            (
                r##"<path id="line" d="M0 0L9 9" marker-end="url(#round)"/>"##,
                "rounded square",
            ),
            (
                r##"<path id="line" d="M0 0L9 9" marker-end="url(#oval)"/>"##,
                "ellipse",
            ),
            (
                r##"<path id="line" d="M0 0L9 9" marker-end="url(#thinvee)"/>"##,
                "hairline open arrow",
            ),
            (
                r##"<path id="line" d="M0 0L9 9 L20 0" marker-mid="url(#tri)"/>"##,
                "mid on a corner",
            ),
            (
                r##"<path id="line" d="M0 0A5 5 0 0 1 20 0" marker-mid="url(#tri)" marker-end="url(#tri)"/>"##,
                "mid on an arc",
            ),
            (
                r##"<path id="line" d="M0 0L9 9" marker-end="url(#nothing)"/>"##,
                "missing",
            ),
            (
                r##"<path id="line" d="M0 0L9 9" marker-end="url(#tri)" paint-order="markers"/>"##,
                "order",
            ),
            (
                r##"<polygon id="line" points="0,0 9,9 0,9" marker-end="url(#tri)"/>"##,
                "closed",
            ),
        ] {
            assert_eq!(arrows(&doc(body)), Some(Err(())), "{what}");
        }
        let sheet = doc(
            r##"<style>path{stroke:red}</style><path id="line" d="M0 0L9 9" marker-end="url(#tri)"/>"##,
        );
        assert_eq!(arrows(&sheet), Some(Err(())), "a style sheet");
        assert_eq!(arrows(&doc(r#"<path id="line" d="M0 0L9 9"/>"#)), None);
        assert_eq!(
            arrows(&doc(
                r#"<path id="line" d="M0 0L9 9" style="marker-end:none"/>"#
            )),
            None
        );
    }
}
