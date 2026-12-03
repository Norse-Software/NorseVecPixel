//! The "descriptor" structure of the public PSD file format specification: a small
//! key/value tree used by the modern layer effects, black-and-white and vibrance blocks.
//!
//! Everything is bounds-checked: damaged data gives `None`, never a panic, and the number of
//! items and the depth are capped so a hostile file cannot make the parser run away.

use super::Cursor;

const MAX_DEPTH: usize = 12;
const MAX_ITEMS: usize = 4096;
/// Total values in one descriptor tree.
const MAX_NODES: usize = 50_000;

#[derive(Clone, Debug)]
#[allow(dead_code)] // `Text` is parsed so that descriptors with text values are accepted
pub(crate) enum Value {
    Obj(Desc),
    List(Vec<Value>),
    Num(f64),
    Text(String),
    /// An enumerated value: the member's name (for example `OutF`).
    Enum(String),
    Bool(bool),
    Other,
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // `class` is kept for debugging and for tests
pub(crate) struct Desc {
    pub class: String,
    pub items: Vec<(String, Value)>,
}

impl Desc {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn num(&self, key: &str) -> Option<f64> {
        match self.get(key)? {
            Value::Num(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }
    pub fn boolean(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn enum_(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Enum(s) => Some(s),
            _ => None,
        }
    }
    pub fn obj(&self, key: &str) -> Option<&Desc> {
        match self.get(key)? {
            Value::Obj(d) => Some(d),
            _ => None,
        }
    }
    pub fn list(&self, key: &str) -> Option<&[Value]> {
        match self.get(key)? {
            Value::List(v) => Some(v),
            _ => None,
        }
    }
    /// A colour object (`Rd  `, `Grn `, `Bl  ` on a 0..255 scale) as sRGB 0..1.
    pub fn colour(&self, key: &str) -> Option<[f32; 3]> {
        let c = self.obj(key)?;
        let f = |k: &str| c.num(k).map(|v| (v / 255.0).clamp(0.0, 1.0) as f32);
        Some([f("Rd  ")?, f("Grn ")?, f("Bl  ")?])
    }
}

/// Parses a descriptor that starts at `offset` in `data`.
fn parse_at(data: &[u8], offset: usize) -> Option<Desc> {
    let mut c = Cursor {
        bytes: data,
        pos: offset,
    };
    let mut nodes = 0usize;
    descriptor(&mut c, 0, &mut nodes)
}

/// Blocks start with one or two version numbers before the descriptor; which of them a block
/// has is tried out (a wrong guess fails on a nonsense length).
pub(crate) fn parse_tolerant(data: &[u8]) -> Option<Desc> {
    [8usize, 4, 0].into_iter().find_map(|o| parse_at(data, o))
}

fn unicode(c: &mut Cursor) -> Option<String> {
    let n = c.u32()? as usize;
    let raw = c.take(n.checked_mul(2)?)?;
    let units: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_be_bytes(*p))
        .collect();
    Some(
        String::from_utf16_lossy(&units)
            .trim_end_matches('\0')
            .to_string(),
    )
}

/// A key or class id: a length (0 means four characters) and the characters.
fn id(c: &mut Cursor) -> Option<String> {
    let n = c.u32()? as usize;
    let n = if n == 0 { 4 } else { n };
    if n > 256 {
        return None;
    }
    Some(String::from_utf8_lossy(c.take(n)?).into_owned())
}

fn descriptor(c: &mut Cursor, depth: usize, nodes: &mut usize) -> Option<Desc> {
    if depth > MAX_DEPTH {
        return None;
    }
    unicode(c)?; // the descriptor's display name
    let class = id(c)?;
    let count = c.u32()? as usize;
    if count > MAX_ITEMS {
        return None;
    }
    let mut items = Vec::new();
    for _ in 0..count {
        let key = id(c)?;
        let v = value(c, depth, nodes)?;
        items.push((key, v));
    }
    Some(Desc { class, items })
}

fn value(c: &mut Cursor, depth: usize, nodes: &mut usize) -> Option<Value> {
    *nodes += 1;
    if *nodes > MAX_NODES {
        return None;
    }
    let ty = c.take(4)?;
    Some(match ty {
        b"Objc" | b"GlbO" => Value::Obj(descriptor(c, depth + 1, nodes)?),
        b"VlLs" => {
            let n = c.u32()? as usize;
            if n > MAX_ITEMS {
                return None;
            }
            let mut v = Vec::new();
            for _ in 0..n {
                v.push(value(c, depth + 1, nodes)?);
            }
            Value::List(v)
        }
        b"doub" => Value::Num(f64::from_be_bytes(c.take(8)?.try_into().ok()?)),
        b"UntF" => {
            c.take(4)?;
            Value::Num(f64::from_be_bytes(c.take(8)?.try_into().ok()?))
        }
        b"UnFl" => {
            c.take(4)?;
            Value::Num(f64::from(f32::from_be_bytes(c.take(4)?.try_into().ok()?)))
        }
        b"TEXT" => Value::Text(unicode(c)?),
        b"enum" => {
            id(c)?;
            Value::Enum(id(c)?)
        }
        b"long" => Value::Num(f64::from(c.u32()? as i32)),
        b"comp" => Value::Num(i64::from_be_bytes(c.take(8)?.try_into().ok()?) as f64),
        b"bool" => Value::Bool(c.u8()? != 0),
        b"tdta" | b"alis" => {
            let n = c.u32()? as usize;
            c.take(n)?;
            Value::Other
        }
        b"type" | b"GlbC" => {
            unicode(c)?;
            id(c)?;
            Value::Other
        }
        _ => return None,
    })
}

#[cfg(test)]
pub(crate) mod build {
    //! A writer for descriptors, for the tests.
    pub fn id(out: &mut Vec<u8>, s: &str) {
        if s.len() == 4 {
            out.extend_from_slice(&0u32.to_be_bytes());
        } else {
            out.extend_from_slice(&(s.len() as u32).to_be_bytes());
        }
        out.extend_from_slice(s.as_bytes());
    }
    pub fn head(out: &mut Vec<u8>, class: &str, count: u32) {
        out.extend_from_slice(&0u32.to_be_bytes()); // empty name
        id(out, class);
        out.extend_from_slice(&count.to_be_bytes());
    }
    pub fn key(out: &mut Vec<u8>, k: &str, ty: &[u8; 4]) {
        id(out, k);
        out.extend_from_slice(ty);
    }
    pub fn boolean(out: &mut Vec<u8>, k: &str, v: bool) {
        key(out, k, b"bool");
        out.push(u8::from(v));
    }
    pub fn unit(out: &mut Vec<u8>, k: &str, unit: &[u8; 4], v: f64) {
        key(out, k, b"UntF");
        out.extend_from_slice(unit);
        out.extend_from_slice(&v.to_be_bytes());
    }
    pub fn long(out: &mut Vec<u8>, k: &str, v: i32) {
        key(out, k, b"long");
        out.extend_from_slice(&v.to_be_bytes());
    }
    pub fn enumeration(out: &mut Vec<u8>, k: &str, ty: &str, v: &str) {
        key(out, k, b"enum");
        id(out, ty);
        id(out, v);
    }
    pub fn colour(out: &mut Vec<u8>, k: &str, rgb: [f64; 3]) {
        key(out, k, b"Objc");
        head(out, "RGBC", 3);
        for (n, v) in ["Rd  ", "Grn ", "Bl  "].iter().zip(rgb) {
            key(out, n, b"doub");
            out.extend_from_slice(&v.to_be_bytes());
        }
    }
    /// A sub-object header: key, type, class, item count.
    pub fn object(out: &mut Vec<u8>, k: &str, class: &str, count: u32) {
        key(out, k, b"Objc");
        head(out, class, count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_descriptor_round_trips_and_damaged_ones_are_refused() {
        let mut d = Vec::new();
        d.extend_from_slice(&16u32.to_be_bytes());
        build::head(&mut d, "null", 3);
        build::boolean(&mut d, "enab", true);
        build::unit(&mut d, "Opct", b"#Prc", 75.0);
        build::colour(&mut d, "Clr ", [255.0, 0.0, 51.0]);
        let parsed = parse_tolerant(&d).expect("parses");
        assert_eq!(parsed.boolean("enab"), Some(true));
        assert_eq!(parsed.num("Opct"), Some(75.0));
        let c = parsed.colour("Clr ").expect("colour");
        assert!((c[2] - 0.2).abs() < 1e-6);
        for cut in 0..d.len() {
            // Truncated data never panics.
            let _ = parse_tolerant(&d[..cut]);
        }
        // A huge declared item count is refused.
        let mut bomb = Vec::new();
        bomb.extend_from_slice(&16u32.to_be_bytes());
        build::head(&mut bomb, "null", u32::MAX);
        assert!(parse_tolerant(&bomb).is_none());
    }
}
