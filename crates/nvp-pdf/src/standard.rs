//! The parts of a file that PDF/X and PDF/A ask for beyond the drawing: the output intent with
//! its ICC profile, XMP metadata that matches the document information dictionary, the file
//! version and the file identifier.
//!
//! What is implemented (clause numbers of the standards as far as they were known when this was
//! written; nothing here was checked by an independent validator such as veraPDF or Acrobat):
//! - PDF/X-1a:2003 (ISO 15930-4): header %PDF-1.4; Info /GTS_PDFXVersion (PDF/X-1:2003) and
//!   /GTS_PDFXConformance (PDF/X-1a:2003), /Title, /CreationDate, /ModDate, /Trapped /False;
//!   one /OutputIntents entry /S /GTS_PDFX with /OutputConditionIdentifier and the CMYK profile
//!   as /DestOutputProfile; trailer /ID; TrimBox and BleedBox on every page; only DeviceCMYK,
//!   DeviceGray and Separation colour; no transparency (no soft masks, constant alpha 1, normal
//!   blending: layers that need it are flattened onto white); all fonts embedded; no
//!   annotations (links are left out); no encryption.
//! - PDF/X-4 (ISO 15930-7:2010): header %PDF-1.6; XMP with pdfxid:GTS_PDFXVersion "PDF/X-4",
//!   xmp dates, dc:title, pdf:Trapped, xmpMM:DocumentID/InstanceID/VersionID/RenditionClass;
//!   Info /GTS_PDFXVersion and /Trapped; output intent as for X-1a; transparency kept; colour as
//!   for X-1a; fonts embedded; no annotations.
//! - PDF/A-2b (ISO 19005-2:2011, level B): header %PDF-1.7 with the binary comment; XMP with
//!   pdfaid:part 2 / conformance B and values equal to the Info dictionary (title, author,
//!   producer, creator tool, dates); /OutputIntents /S /GTS_PDFA1 with the sRGB profile (RGB and
//!   grey output) or the CMYK profile; trailer /ID; fonts embedded; images without /Interpolate;
//!   link annotations with the Print flag; no encryption, no JavaScript.

use pdf_writer::types::{OutputIntentSubtype, TrappingStatus};
use pdf_writer::writers::{Catalog, DocumentInfo};
use pdf_writer::{Date, Filter, Finish, Pdf, Ref, TextStr};

use crate::{Ctx, PdfColour, PdfOptions, PdfStandard};

pub(crate) const PRODUCER: &str = "Norse Vecpixel";

/// What was prepared for the catalog, the Info dictionary and the trailer.
pub(crate) struct Meta {
    standard: PdfStandard,
    title: String,
    author: String,
    /// UTC: year, month, day, hour, minute, second.
    now: [u32; 6],
    doc_id: [u8; 16],
    instance_id: [u8; 16],
    metadata: Option<Ref>,
    intent: Option<Intent>,
}

struct Intent {
    profile: Ref,
    subtype: OutputIntentSubtype<'static>,
    identifier: String,
    condition: String,
}

/// Days since 1970-01-01 to a calendar date (the proleptic Gregorian calendar; the well-known
/// "civil from days" arithmetic).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The time now (UTC), split up.
fn now_utc() -> [u32; 6] {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400) as u32;
    [
        y.clamp(1970, 9999) as u32,
        m,
        d,
        s / 3600,
        s / 60 % 60,
        s % 60,
    ]
}

/// Sixteen bytes that differ between files: a hash of the title, the time and a counter.
fn fresh_id(seed: &str, salt: u64) -> [u8; 16] {
    use std::hash::{Hash, Hasher};
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut out = [0u8; 16];
    for (half, chunk) in out.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (seed, salt, n, nanos, half, std::process::id()).hash(&mut h);
        chunk.copy_from_slice(&Hasher::finish(&h).to_be_bytes());
    }
    out
}

fn uuid(b: &[u8; 16]) -> String {
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "uuid:{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// Text for XML: the five special characters escaped, control characters dropped.
fn xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn xmp_date(t: &[u32; 6]) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        t[0], t[1], t[2], t[3], t[4], t[5]
    )
}

fn pdf_date(t: &[u32; 6]) -> Date {
    Date::new(t[0] as u16)
        .month(t[1] as u8)
        .day(t[2] as u8)
        .hour(t[3] as u8)
        .minute(t[4] as u8)
        .second(t[5] as u8)
        .utc_offset_hour(0)
}

/// The XMP packet for the file.
fn xmp(m: &Meta) -> String {
    let date = xmp_date(&m.now);
    let mut props = String::new();
    props.push_str("<dc:format>application/pdf</dc:format>\n");
    props.push_str(&format!(
        "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>\n",
        xml(&m.title)
    ));
    if !m.author.is_empty() {
        props.push_str(&format!(
            "<dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>\n",
            xml(&m.author)
        ));
    }
    props.push_str(&format!(
        "<xmp:CreateDate>{date}</xmp:CreateDate>\n<xmp:ModifyDate>{date}</xmp:ModifyDate>\n\
         <xmp:MetadataDate>{date}</xmp:MetadataDate>\n<xmp:CreatorTool>{PRODUCER}</xmp:CreatorTool>\n\
         <pdf:Producer>{PRODUCER}</pdf:Producer>\n"
    ));
    props.push_str(&format!(
        "<xmpMM:DocumentID>{}</xmpMM:DocumentID>\n<xmpMM:InstanceID>{}</xmpMM:InstanceID>\n",
        uuid(&m.doc_id),
        uuid(&m.instance_id)
    ));
    let mut ns = String::from(
        " xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n \
         xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\"\n xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\"",
    );
    match m.standard {
        PdfStandard::X1a => {
            ns.push_str("\n xmlns:pdfx=\"http://ns.adobe.com/pdfx/1.3/\"");
            props.push_str(
                "<pdf:Trapped>False</pdf:Trapped>\n<pdfx:GTS_PDFXVersion>PDF/X-1:2003</pdfx:GTS_PDFXVersion>\n\
                 <pdfx:GTS_PDFXConformance>PDF/X-1a:2003</pdfx:GTS_PDFXConformance>\n",
            );
        }
        PdfStandard::X4 => {
            ns.push_str("\n xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\"");
            props.push_str(
                "<pdf:Trapped>False</pdf:Trapped>\n<xmpMM:VersionID>1</xmpMM:VersionID>\n\
                 <xmpMM:RenditionClass>default</xmpMM:RenditionClass>\n\
                 <pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>\n",
            );
        }
        PdfStandard::A2b => {
            ns.push_str("\n xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\"");
            props.push_str(
                "<pdfaid:part>2</pdfaid:part>\n<pdfaid:conformance>B</pdfaid:conformance>\n",
            );
        }
        PdfStandard::None => {}
    }
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\"\n{ns}>\n{props}</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n\
         <?xpacket end=\"w\"?>"
    )
}

/// The title a standard file carries (PDF/X needs one).
fn title_for(opts: &PdfOptions) -> String {
    let t = opts.title.trim();
    if t.is_empty() && opts.standard != PdfStandard::None {
        "Untitled".into()
    } else {
        t.to_string()
    }
}

/// Writes the output intent profile and the XMP stream (for a standard) and works out what the
/// catalog, Info dictionary and trailer get.
pub(crate) fn prepare(ctx: &mut Ctx, pages: usize) -> Meta {
    let opts = ctx.opts;
    let title = title_for(opts);
    let mut m = Meta {
        standard: opts.standard,
        author: opts.author.trim().to_string(),
        now: now_utc(),
        doc_id: fresh_id(&title, pages as u64),
        instance_id: fresh_id(&title, pages as u64 + 1),
        title,
        metadata: None,
        intent: None,
    };
    if opts.standard == PdfStandard::None {
        return m;
    }
    // The output intent: the print profile for PDF/X and for CMYK PDF/A, else sRGB.
    let cmyk = opts.cmyk_profile(ctx.doc).cloned();
    let use_cmyk = opts.standard.is_x() || opts.colour == PdfColour::Cmyk;
    let (bytes, n, identifier, condition) = match (use_cmyk, cmyk) {
        (true, Some(p)) => (p.bytes.to_vec(), 4, "Custom".to_string(), p.name.clone()),
        (true, None) => (Vec::new(), 4, String::new(), String::new()),
        (false, _) => (
            nvp_color::icc::Profile::Srgb
                .icc_bytes()
                .unwrap_or_default(),
            3,
            "sRGB IEC61966-2.1".to_string(),
            "sRGB IEC61966-2.1".to_string(),
        ),
    };
    if !bytes.is_empty() {
        let id = ctx.refs.next();
        let packed = crate::pic::deflate(&bytes);
        let mut s = ctx.pdf.icc_profile(id, &packed);
        s.n(n);
        s.filter(Filter::FlateDecode);
        s.finish();
        m.intent = Some(Intent {
            profile: id,
            subtype: if opts.standard.is_x() {
                OutputIntentSubtype::PDFX
            } else {
                OutputIntentSubtype::PDFA
            },
            identifier,
            condition,
        });
    }
    // XMP metadata (uncompressed, so readers that look for the packet find it).
    let id = ctx.refs.next();
    let packet = xmp(&m);
    ctx.pdf.metadata(id, packet.as_bytes()).finish();
    m.metadata = Some(id);
    m
}

pub(crate) fn catalog_entries(cat: &mut Catalog, m: &Meta) {
    if let Some(id) = m.metadata {
        cat.metadata(id);
    }
    if let Some(i) = &m.intent {
        let mut list = cat.output_intents();
        let mut oi = list.push();
        oi.subtype(i.subtype)
            .output_condition_identifier(TextStr(&i.identifier))
            .output_condition(TextStr(&i.condition))
            .info(TextStr(&i.condition))
            .dest_output_profile(i.profile);
        oi.finish();
        list.finish();
    }
}

pub(crate) fn info_entries(di: &mut DocumentInfo, m: &Meta, opts: &PdfOptions) {
    if !m.title.is_empty() {
        di.title(TextStr(&m.title));
    }
    if !m.author.is_empty() {
        di.author(TextStr(&m.author));
    }
    if opts.standard == PdfStandard::None {
        return;
    }
    di.creator(TextStr(PRODUCER));
    di.creation_date(pdf_date(&m.now));
    di.modified_date(pdf_date(&m.now));
    match opts.standard {
        PdfStandard::X1a => {
            di.trapped(TrappingStatus::NotTrapped);
            di.pair(
                pdf_writer::Name(b"GTS_PDFXVersion"),
                TextStr("PDF/X-1:2003"),
            );
            di.pair(
                pdf_writer::Name(b"GTS_PDFXConformance"),
                TextStr("PDF/X-1a:2003"),
            );
        }
        PdfStandard::X4 => {
            di.trapped(TrappingStatus::NotTrapped);
            di.pair(pdf_writer::Name(b"GTS_PDFXVersion"), TextStr("PDF/X-4"));
        }
        _ => {}
    }
}

/// The header version and the trailer's identifier.
pub(crate) fn finish_file(pdf: &mut Pdf, m: &Meta) {
    match m.standard {
        PdfStandard::X1a => pdf.set_version(1, 4),
        PdfStandard::X4 => pdf.set_version(1, 6),
        _ => pdf.set_version(1, 7),
    }
    pdf.set_file_id((m.doc_id.to_vec(), m.instance_id.to_vec()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_dates_are_right() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(20_757), (2026, 10, 31));
        assert_eq!(civil(-1), (1969, 12, 31));
    }

    #[test]
    fn xml_text_is_escaped() {
        assert_eq!(xml("a<b & \"c\"\u{7}"), "a&lt;b &amp; &quot;c&quot;");
    }
}
