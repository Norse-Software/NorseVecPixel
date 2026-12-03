//! Fonts in the file: the faces text was set in, cut down to the glyphs used, with a map from
//! glyphs back to characters so the text can be selected and searched.

use nvp_text::TextFont;
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Filter, Finish, Name, Rect, Ref, Str};
use skrifa::instance::{LocationRef, Size};
use skrifa::raw::TableProvider;
use skrifa::string::StringId;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use subsetter::GlyphRemapper;

use crate::pic::deflate;
use crate::{Ctx, Refs};

/// One face that is embedded.
struct Face {
    key: (u64, u32),
    bytes: Vec<u8>,
    index: u32,
    id: Ref,
    remap: GlyphRemapper,
    /// What each glyph (by its number in the subset) stands for.
    text: std::collections::BTreeMap<u16, String>,
}

/// All embedded faces of the file.
#[derive(Default)]
pub(crate) struct FontBook {
    faces: Vec<Face>,
    /// Faces that cannot be embedded.
    refused: Vec<(u64, u32)>,
}

/// Whether the font's licence bits allow putting it into a document, and a trial subset works.
fn embeddable(bytes: &[u8], index: u32) -> bool {
    let Ok(font) = FontRef::from_index(bytes, index) else {
        return false;
    };
    if let Ok(os2) = font.os2() {
        let t = os2.fs_type();
        // Restricted licence (bit 1) or bitmaps only (bit 9): not for embedding.
        if t & 0x0002 != 0 || t & 0x0200 != 0 {
            return false;
        }
    }
    std::panic::catch_unwind(|| subsetter::subset(bytes, index, &GlyphRemapper::new()).is_ok())
        .unwrap_or(false)
}

impl FontBook {
    /// The number of the face `f` is embedded as, or `None` when it cannot be.
    pub(crate) fn face(&mut self, refs: &mut Refs, f: &TextFont) -> Option<usize> {
        let key = (f.file_id(), f.index);
        if let Some(i) = self.faces.iter().position(|x| x.key == key) {
            return Some(i);
        }
        if self.refused.contains(&key) {
            return None;
        }
        if f.variable || !embeddable(f.bytes(), f.index) {
            self.refused.push(key);
            return None;
        }
        self.faces.push(Face {
            key,
            bytes: f.bytes().to_vec(),
            index: f.index,
            id: refs.next(),
            remap: GlyphRemapper::new(),
            text: Default::default(),
        });
        Some(self.faces.len() - 1)
    }

    pub(crate) fn id(&self, face: usize) -> Ref {
        self.faces[face].id
    }

    /// Takes glyph `old` of the face into the subset: its number there. `text` is what it
    /// stands for.
    pub(crate) fn use_glyph(&mut self, face: usize, old: u16, text: &str) -> u16 {
        let f = &mut self.faces[face];
        let new = f.remap.remap(old);
        if !text.is_empty() {
            f.text.entry(new).or_insert_with(|| text.to_string());
        }
        new
    }
}

/// Whether the face's outlines are CFF (an OpenType font file, which PDF 1.4 cannot embed).
pub(crate) fn is_cff(f: &TextFont) -> bool {
    FontRef::from_index(f.bytes(), f.index).is_ok_and(|font| {
        font.table_data(skrifa::raw::types::Tag::new(b"CFF "))
            .is_some()
            || font
                .table_data(skrifa::raw::types::Tag::new(b"CFF2"))
                .is_some()
    })
}

/// The face's full name, for messages.
pub(crate) fn font_name(f: &TextFont) -> String {
    FontRef::from_index(f.bytes(), f.index)
        .ok()
        .and_then(|font| {
            font.localized_strings(StringId::FULL_NAME)
                .next()
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "unnamed font".into())
}

/// A name that is safe in a PDF name: letters and digits only.
fn plain(name: &str) -> String {
    let s: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
    if s.is_empty() { "Font".into() } else { s }
}

/// Writes every embedded face.
pub(crate) fn write_all(ctx: &mut Ctx) {
    let book = std::mem::take(&mut ctx.book);
    for (n, f) in book.faces.iter().enumerate() {
        if f.remap.num_gids() <= 1 {
            // Nothing but .notdef was used: nothing refers to the face.
            continue;
        }
        if write_face(ctx, f, n).is_none() {
            ctx.note("A font could not be embedded; its text may show with another font".into());
        }
    }
}

fn write_face(ctx: &mut Ctx, f: &Face, n: usize) -> Option<()> {
    let sub = std::panic::catch_unwind(|| subsetter::subset(&f.bytes, f.index, &f.remap))
        .ok()?
        .ok()?;
    let font = FontRef::from_index(&f.bytes, f.index).ok()?;
    let loc = LocationRef::default();
    let m = font.metrics(Size::unscaled(), loc);
    let upem = f32::from(m.units_per_em.max(1));
    let k = 1000.0 / upem;
    let gm = font.glyph_metrics(Size::unscaled(), loc);
    let widths: Vec<f32> = f
        .remap
        .remapped_gids()
        .map(|old| {
            gm.advance_width(GlyphId::new(u32::from(old)))
                .unwrap_or(0.0)
                * k
        })
        .collect();
    let name = font
        .localized_strings(StringId::POSTSCRIPT_NAME)
        .next()
        .map(|s| s.to_string())
        .unwrap_or_default();
    // A subset's name starts with six capital letters, one set per face.
    let tag: String = (0..6)
        .map(|i| char::from(b'A' + ((n * 7 + i * 3) % 26) as u8))
        .collect();
    let base = format!("{tag}+{}", plain(&name));
    let cff = sub.starts_with(b"OTTO");

    let (cid, desc, file, cmap) = (
        ctx.refs.next(),
        ctx.refs.next(),
        ctx.refs.next(),
        ctx.refs.next(),
    );
    ctx.pdf
        .type0_font(f.id)
        .base_font(Name(base.as_bytes()))
        .encoding_predefined(Name(b"Identity-H"))
        .descendant_font(cid)
        .to_unicode(cmap);
    let mut c = ctx.pdf.cid_font(cid);
    c.subtype(if cff {
        CidFontType::Type0
    } else {
        CidFontType::Type2
    })
    .base_font(Name(base.as_bytes()))
    .system_info(SystemInfo {
        registry: Str(b"Adobe"),
        ordering: Str(b"Identity"),
        supplement: 0,
    })
    .font_descriptor(desc)
    .default_width(0.0);
    if !cff {
        c.cid_to_gid_map_predefined(Name(b"Identity"));
    }
    c.widths().consecutive(0, widths.iter().copied());
    c.finish();

    let b = m.bounds.map_or([0.0, 0.0, upem, upem], |b| {
        [b.x_min, b.y_min, b.x_max, b.y_max]
    });
    let mut flags = FontFlags::SYMBOLIC;
    if m.italic_angle != 0.0 {
        flags |= FontFlags::ITALIC;
    }
    if m.is_monospace {
        flags |= FontFlags::FIXED_PITCH;
    }
    let mut d = ctx.pdf.font_descriptor(desc);
    d.name(Name(base.as_bytes()))
        .flags(flags)
        .bbox(Rect::new(b[0] * k, b[1] * k, b[2] * k, b[3] * k))
        .italic_angle(m.italic_angle)
        .ascent(m.ascent * k)
        .descent(m.descent * k)
        .cap_height(m.cap_height.unwrap_or(m.ascent) * k)
        .stem_v(80.0);
    if cff {
        d.font_file3(file);
    } else {
        d.font_file2(file);
    }
    d.finish();

    let packed = deflate(&sub);
    let mut s = ctx.pdf.stream(file, &packed);
    s.filter(Filter::FlateDecode);
    if cff {
        s.pair(Name(b"Subtype"), Name(b"OpenType"));
    } else {
        s.pair(Name(b"Length1"), sub.len() as i32);
    }
    s.finish();

    let mut map = UnicodeCmap::new(
        Name(b"Custom"),
        SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"UCS"),
            supplement: 0,
        },
    );
    for (&gid, text) in &f.text {
        map.pair_with_multiple(gid, text.chars());
    }
    ctx.pdf.cmap(cmap, &map.finish());
    Some(())
}
