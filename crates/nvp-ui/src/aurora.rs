//! The "Aurora" drawings of the built-in file dialog: the glass folder whose front runs from the
//! accent into the look's second hue (`Tokens::aurora`) with two light ribbons, and the gradient
//! ring round the chosen tile.
//!
//! The folders are own drawings on a 48 grid (`assets/icons/own/folder-*.svg`, MIT like every
//! icon of the program). The files are written in Frost's dark colours; the program puts the
//! colours of the look in use into the text before resvg draws it, so each look and size has its
//! own picture (cached by egui under its own address). Three drawings:
//! - `folder-aurora.svg`: the full folder (gradient front, a light ribbon, a pearl edge and a
//!   thin lower line);
//! - `folder-aurora-small.svg`: for 24 physical pixels and below, without the lower line (it
//!   turns to mush that small);
//! - `folder-plain.svg`: the high-contrast look, flat: a solid front in the accent over a darker
//!   back, no light at all.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use egui::{Color32, Image, Vec2};

use crate::theme::{self, Look, Mode, Tokens};

const LARGE: &str = include_str!("../../../assets/icons/own/folder-aurora.svg");
const SMALL: &str = include_str!("../../../assets/icons/own/folder-aurora-small.svg");
const PLAIN: &str = include_str!("../../../assets/icons/own/folder-plain.svg");

/// The colours the files are written in (Frost dark), replaced by the look's own.
const FILE_FRONT_A: &str = "#4cc26b";
const FILE_FRONT_B: &str = "#3fb6c8";
const FILE_BACK: &str = "#2c7f8c";

/// A folder covering this many physical pixels or fewer uses the small drawing.
pub const SMALL_FOLDER_UP_TO: f32 = 24.0;

/// Which drawing of the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Drawing {
    Large,
    Small,
    Plain,
}

impl Drawing {
    fn source(self) -> &'static str {
        match self {
            Drawing::Large => LARGE,
            Drawing::Small => SMALL,
            Drawing::Plain => PLAIN,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Drawing::Large => "large",
            Drawing::Small => "small",
            Drawing::Plain => "plain",
        }
    }
}

/// The drawing for a folder `size` points square at `ppp` physical pixels per point.
pub fn drawing_for(size: f32, ppp: f32, mode: Mode) -> Drawing {
    if mode == Mode::HighContrast {
        Drawing::Plain
    } else if size * ppp <= SMALL_FOLDER_UP_TO {
        Drawing::Small
    } else {
        Drawing::Large
    }
}

/// The three colours of a folder: the two ends of the front's diagonal gradient and the back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderInk {
    pub front_a: Color32,
    pub front_b: Color32,
    pub back: Color32,
}

/// The folder colours of a look. Dark looks run from the light end of the accent (`accent_2`)
/// into the aurora hue; light looks start from a clear tint of their deep accent so the
/// gradient still shows; high contrast is the plain accent.
pub fn folder_ink(t: &Tokens, mode: Mode) -> FolderInk {
    let (front_a, front_b) = match mode {
        Mode::Dark => (t.accent_2, t.aurora),
        Mode::Light => (theme::mix(t.accent, Color32::WHITE, 0.22), t.aurora),
        Mode::HighContrast => (t.accent, t.accent),
    };
    let back = match mode {
        Mode::HighContrast => theme::mix(t.accent, Color32::BLACK, 0.45),
        _ => theme::mix(front_b, Color32::BLACK, 0.30),
    };
    FolderInk {
        front_a,
        front_b,
        back,
    }
}

fn hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// The SVG text of a drawing in `ink`.
pub fn folder_svg(drawing: Drawing, ink: FolderInk) -> String {
    // Through marks first, so a look colour that happens to be another placeholder is safe.
    drawing
        .source()
        .replace(FILE_FRONT_A, "@front-a@")
        .replace(FILE_FRONT_B, "@front-b@")
        .replace(FILE_BACK, "@back@")
        .replace("@front-a@", &hex(ink.front_a))
        .replace("@front-b@", &hex(ink.front_b))
        .replace("@back@", &hex(ink.back))
}

/// The folder of the look in use, `size` points square.
pub fn folder(size: f32) -> Image<'static> {
    let (look, mode) = (theme::look(), theme::mode());
    let drawing = drawing_for(size, crate::icons::pixels_per_point(), mode);
    let uri = format!(
        "bytes://folder-aurora/{}-{}-{}.svg",
        look_word(look),
        mode_word(mode),
        drawing.word()
    );
    Image::from_bytes(uri.clone(), bytes(&uri, drawing, look, mode))
        .fit_to_exact_size(Vec2::splat(size))
}

/// The SVG bytes of one look and drawing, made once.
fn bytes(uri: &str, drawing: Drawing, look: Look, mode: Mode) -> Arc<[u8]> {
    static MADE: OnceLock<Mutex<HashMap<String, Arc<[u8]>>>> = OnceLock::new();
    let mut made = MADE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    made.entry(uri.to_string())
        .or_insert_with(|| {
            let ink = folder_ink(&Tokens::pack(look, mode), mode);
            Arc::from(folder_svg(drawing, ink).into_bytes())
        })
        .clone()
}

fn look_word(look: Look) -> &'static str {
    match look {
        Look::Frost => "frost",
        Look::Navy => "navy",
        Look::Rose => "rose",
    }
}

fn mode_word(mode: Mode) -> &'static str {
    match mode {
        Mode::Dark => "dark",
        Mode::Light => "light",
        Mode::HighContrast => "hc",
    }
}

/// The two ends of the ring round the chosen tile (top left, bottom right).
pub fn ring_colours(t: &Tokens, mode: Mode) -> (Color32, Color32) {
    match mode {
        Mode::HighContrast => (t.accent, t.accent),
        _ => (t.accent_2, t.aurora),
    }
}

/// Paints a ring `width` wide just inside `rect` (corner radius `radius` on its outside), its
/// colour running diagonally from `from` at the top left to `to` at the bottom right. egui has
/// no gradient strokes, so the ring is a mesh: matching points on the outer and inner edge
/// (same corner centres, same angles), two triangles between each pair.
pub fn paint_gradient_ring(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    width: f32,
    from: Color32,
    to: Color32,
) {
    if let Some(mesh) = gradient_ring(rect, radius, width, from, to) {
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// The mesh of `paint_gradient_ring` (None when there is nothing to draw).
pub fn gradient_ring(
    rect: egui::Rect,
    radius: f32,
    width: f32,
    from: Color32,
    to: Color32,
) -> Option<egui::Mesh> {
    if !(radius.is_finite() && width.is_finite() && rect.is_finite()) {
        return None;
    }
    let radius = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let width = width.min(radius).max(0.0);
    if width <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    const STEPS: usize = 8;
    let corners = [
        (
            egui::pos2(rect.right() - radius, rect.top() + radius),
            -90.0_f32,
        ),
        (
            egui::pos2(rect.right() - radius, rect.bottom() - radius),
            0.0,
        ),
        (
            egui::pos2(rect.left() + radius, rect.bottom() - radius),
            90.0,
        ),
        (egui::pos2(rect.left() + radius, rect.top() + radius), 180.0),
    ];
    let colour = |p: egui::Pos2| {
        let k = ((p.x - rect.left()) / rect.width() + (p.y - rect.top()) / rect.height()) / 2.0;
        from.lerp_to_gamma(to, k.clamp(0.0, 1.0))
    };
    let mut mesh = egui::Mesh::default();
    for (centre, start) in corners {
        for i in 0..=STEPS {
            let a = (start + 90.0 * i as f32 / STEPS as f32).to_radians();
            let dir = egui::vec2(a.cos(), a.sin());
            let outer = centre + dir * radius;
            let inner = centre + dir * (radius - width);
            mesh.colored_vertex(outer, colour(outer));
            mesh.colored_vertex(inner, colour(inner));
        }
    }
    let n = mesh.vertices.len() as u32;
    for i in (0..n).step_by(2) {
        let (o0, i0, o1, i1) = (i, i + 1, (i + 2) % n, (i + 3) % n);
        mesh.add_triangle(o0, i0, o1);
        mesh.add_triangle(i0, i1, o1);
    }
    Some(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws `svg` at `px` x `px` and returns its pixels (premultiplied RGBA).
    fn draw(svg: &str, px: u32) -> Vec<[u8; 4]> {
        let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default())
            .expect("the folder parses");
        let mut map = resvg::tiny_skia::Pixmap::new(px, px).expect("pixmap");
        let s = tree.size();
        let t =
            resvg::tiny_skia::Transform::from_scale(px as f32 / s.width(), px as f32 / s.height());
        resvg::render(&tree, t, &mut map.as_mut());
        map.pixels()
            .iter()
            .map(|p| [p.red(), p.green(), p.blue(), p.alpha()])
            .collect()
    }

    fn looks() -> Vec<(Look, Mode)> {
        let mut v = Vec::new();
        for look in Look::ALL {
            for mode in [Mode::Dark, Mode::Light, Mode::HighContrast] {
                v.push((look, mode));
            }
        }
        v
    }

    #[test]
    fn every_drawing_holds_the_placeholder_colours_it_is_recoloured_through() {
        for d in [Drawing::Large, Drawing::Small] {
            for c in [FILE_FRONT_A, FILE_FRONT_B, FILE_BACK] {
                assert_eq!(d.source().matches(c).count(), 1, "{d:?} {c}");
            }
        }
        assert_eq!(PLAIN.matches(FILE_FRONT_A).count(), 1);
        assert_eq!(PLAIN.matches(FILE_BACK).count(), 1);
        assert!(!PLAIN.contains("Gradient"), "the plain folder is flat");
        assert!(
            LARGE.len() > SMALL.len(),
            "the small folder leaves the lower line out"
        );
    }

    #[test]
    fn every_look_draws_its_folder_in_its_own_colours_at_every_size() {
        for (look, mode) in looks() {
            let t = Tokens::pack(look, mode);
            let ink = folder_ink(&t, mode);
            for size in [16.0, 20.0, 24.0, 30.0, 60.0, 90.0] {
                let drawing = drawing_for(size, 1.0, mode);
                let svg = folder_svg(drawing, ink);
                assert!(svg.contains(&hex(ink.front_a)), "{look:?} {mode:?}");
                assert!(svg.contains(&hex(ink.back)), "{look:?} {mode:?}");
                assert!(!svg.contains('@'), "{look:?} {mode:?}: a mark left in");
                let px = draw(&svg, size as u32);
                let ink_px = px.iter().filter(|p| p[3] > 200).count();
                let share = ink_px as f32 / px.len() as f32;
                assert!(
                    (0.35..0.85).contains(&share),
                    "{look:?} {mode:?} {size}: {share}"
                );
            }
        }
    }

    #[test]
    fn the_front_runs_from_the_accent_into_the_aurora_hue() {
        for look in Look::ALL {
            for mode in [Mode::Dark, Mode::Light] {
                let t = Tokens::pack(look, mode);
                let ink = folder_ink(&t, mode);
                assert_ne!(ink.front_a, ink.front_b, "{look:?} {mode:?}");
                let px = draw(&folder_svg(Drawing::Small, ink), 48);
                // Just inside the front's top left and bottom right corners (below the ribbon).
                let at = |x: usize, y: usize| px[y * 48 + x];
                let near = |p: [u8; 4], c: Color32| {
                    (i32::from(p[0]) - i32::from(c.r())).abs()
                        + (i32::from(p[1]) - i32::from(c.g())).abs()
                        + (i32::from(p[2]) - i32::from(c.b())).abs()
                };
                let tl = at(8, 20);
                let br = at(40, 39);
                assert!(
                    near(tl, ink.front_a) < near(tl, ink.front_b),
                    "{look:?} {mode:?}: top left {tl:?}"
                );
                assert!(
                    near(br, ink.front_b) < near(br, ink.front_a),
                    "{look:?} {mode:?}: bottom right {br:?}"
                );
            }
        }
    }

    #[test]
    fn small_and_high_contrast_folders_use_their_own_drawings() {
        assert_eq!(drawing_for(16.0, 1.0, Mode::Dark), Drawing::Small);
        assert_eq!(drawing_for(24.0, 1.0, Mode::Light), Drawing::Small);
        assert_eq!(drawing_for(16.0, 1.5, Mode::Dark), Drawing::Small);
        assert_eq!(drawing_for(20.0, 1.5, Mode::Dark), Drawing::Large);
        assert_eq!(drawing_for(60.0, 1.0, Mode::Dark), Drawing::Large);
        assert_eq!(drawing_for(60.0, 1.0, Mode::HighContrast), Drawing::Plain);
        assert_eq!(drawing_for(16.0, 1.0, Mode::HighContrast), Drawing::Plain);
    }

    #[test]
    fn the_ring_runs_from_one_colour_to_the_other_and_stays_inside_its_rect() {
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(88.0, 124.0));
        let mesh = gradient_ring(rect, 12.0, 2.0, Color32::RED, Color32::BLUE).expect("a mesh");
        assert!(mesh.is_valid());
        for v in &mesh.vertices {
            assert!(rect.expand(0.01).contains(v.pos), "{:?}", v.pos);
        }
        let tl = mesh
            .vertices
            .iter()
            .min_by(|a, b| (a.pos.x + a.pos.y).total_cmp(&(b.pos.x + b.pos.y)))
            .expect("vertex");
        let br = mesh
            .vertices
            .iter()
            .max_by(|a, b| (a.pos.x + a.pos.y).total_cmp(&(b.pos.x + b.pos.y)))
            .expect("vertex");
        assert!(tl.color.r() > tl.color.b(), "top left is the first colour");
        assert!(
            br.color.b() > br.color.r(),
            "bottom right is the second colour"
        );
        // Vertices come in pairs, one on the outer and one on the inner edge: the ring is 2 wide
        // everywhere, and every inner point lies 2 inside the rect.
        for pair in mesh.vertices.chunks(2) {
            let d = pair[0].pos.distance(pair[1].pos);
            assert!((d - 2.0).abs() < 1e-3, "width {d} at {:?}", pair[0].pos);
            assert!(rect.shrink(1.99).contains(pair[1].pos), "{:?}", pair[1].pos);
        }
    }

    #[test]
    fn nothing_is_drawn_for_an_empty_or_hostile_ring() {
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(10.0, 10.0));
        assert!(gradient_ring(r, 4.0, 0.0, Color32::RED, Color32::BLUE).is_none());
        assert!(
            gradient_ring(egui::Rect::NOTHING, 4.0, 2.0, Color32::RED, Color32::BLUE).is_none()
        );
        assert!(gradient_ring(r, f32::NAN, 2.0, Color32::RED, Color32::BLUE).is_none());
        assert!(gradient_ring(r, 4.0, 2.0, Color32::RED, Color32::BLUE).is_some());
    }

    #[test]
    fn high_contrast_draws_a_flat_folder_and_a_flat_ring() {
        let t = Tokens::pack(Look::Rose, Mode::HighContrast);
        let ink = folder_ink(&t, Mode::HighContrast);
        assert_eq!(ink.front_a, ink.front_b);
        let (a, b) = ring_colours(&t, Mode::HighContrast);
        assert_eq!(a, b);
        assert!(theme::contrast(ink.front_a, t.panel) >= 4.5);
    }
}
