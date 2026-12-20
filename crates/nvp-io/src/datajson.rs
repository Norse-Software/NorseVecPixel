//! JSON data sources with the keys of each record kept in file order (`serde_json::Map` sorts
//! them, which would shuffle the columns).

use nvp_core::DataSource;
use nvp_core::datamerge::{MAX_COLUMNS, MAX_RECORDS};
use serde_json::Value;

/// A JSON object with its keys in file order.
struct Ordered(Vec<(String, Value)>);

impl Ordered {
    fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

impl<'de> serde::Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut m: A,
            ) -> Result<Ordered, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = m.next_entry::<String, Value>()? {
                    if out.len() >= MAX_COLUMNS * 4 {
                        return Err(serde::de::Error::custom("an object with far too many keys"));
                    }
                    out.push((k, v));
                }
                Ok(Ordered(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// One record of the list.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Item {
    Object(Ordered),
    Row(Vec<Value>),
    #[allow(dead_code)]
    Other(serde::de::IgnoredAny),
}

/// An object whose only list is the data (other members are ignored).
struct WrappedList(Vec<Item>);

impl<'de> serde::Deserialize<'de> for WrappedList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = WrappedList;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object holding one list")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut m: A,
            ) -> Result<WrappedList, A::Error> {
                #[derive(serde::Deserialize)]
                #[serde(untagged)]
                enum Field {
                    List(Vec<Item>),
                    Skip(serde::de::IgnoredAny),
                }
                let mut found: Option<Vec<Item>> = None;
                while let Some((_k, v)) = m.next_entry::<String, Field>()? {
                    if let Field::List(l) = v {
                        if found.is_some() {
                            return Err(serde::de::Error::custom("more than one list"));
                        }
                        found = Some(l);
                    }
                }
                found
                    .map(WrappedList)
                    .ok_or_else(|| serde::de::Error::custom("no list"))
            }
        }
        d.deserialize_map(V)
    }
}

/// The whole file.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Top {
    List(Vec<Item>),
    Wrapped(WrappedList),
    #[allow(dead_code)]
    Other(serde::de::IgnoredAny),
}

/// A JSON value as a cell: text as it is, numbers and booleans written out, `null` empty,
/// arrays and objects as compact JSON text.
fn cell_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// A JSON array of objects (columns are the keys, in the order first seen), an array of
/// arrays (the first is the header), or an object holding exactly one array of those.
pub fn parse_json(name: &str, text: &str) -> Result<DataSource, String> {
    let top: Top = serde_json::from_str(text).map_err(|e| format!("Not valid JSON: {e}"))?;
    let list = match top {
        Top::List(l) | Top::Wrapped(WrappedList(l)) => l,
        Top::Other(_) => return Err("Expected a JSON array of records".into()),
    };
    if list.len() > MAX_RECORDS + 1 {
        return Err(format!("Too many records (more than {MAX_RECORDS})"));
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    match list.first() {
        Some(Item::Row(_)) => {
            for r in &list {
                let Item::Row(cells) = r else {
                    return Err("The records are not all arrays".into());
                };
                rows.push(cells.iter().map(cell_of).collect());
            }
        }
        Some(Item::Object(_)) => {
            let mut keys: Vec<String> = Vec::new();
            for r in &list {
                let Item::Object(o) = r else {
                    return Err("The records are not all objects".into());
                };
                for (k, _) in &o.0 {
                    if !keys.contains(k) {
                        if keys.len() >= MAX_COLUMNS {
                            return Err(format!("Too many columns (more than {MAX_COLUMNS})"));
                        }
                        keys.push(k.clone());
                    }
                }
            }
            rows.push(keys.clone());
            for r in &list {
                if let Item::Object(o) = r {
                    rows.push(
                        keys.iter()
                            .map(|k| o.get(k).map(cell_of).unwrap_or_default())
                            .collect(),
                    );
                }
            }
        }
        _ => return Err("The JSON array holds no records".into()),
    }
    DataSource::from_rows(name, rows)
}
