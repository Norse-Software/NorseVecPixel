//! Where a developed (camera RAW) document came from, so it can be developed again.
//!
//! The core knows nothing about RAW files: the record is a file path and the develop settings as
//! name/number pairs (the RAW crate defines the names). It is saved in the `.nvp`, is not part of
//! the picture and is not an undo step.

use crate::Document;

/// The most settings a record keeps (more are dropped when loading).
pub const MAX_SETTINGS: usize = 64;

/// The RAW file a document was developed from and the settings used.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DevelopSource {
    /// The RAW file (as it was when developed; it may have moved since).
    pub path: String,
    /// Name/number pairs of the develop settings.
    pub settings: Vec<(String, f64)>,
}

impl DevelopSource {
    /// Drops nonsense: overlong paths and names, non-finite numbers, too many settings.
    pub fn sanitized(mut self) -> Option<DevelopSource> {
        if self.path.is_empty() || self.path.len() > 4096 || self.path.contains('\0') {
            return None;
        }
        self.settings.retain(|(k, v)| {
            !k.is_empty()
                && k.len() <= 64
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && v.is_finite()
        });
        self.settings.truncate(MAX_SETTINGS);
        Some(self)
    }
}

impl Document {
    /// The RAW file this document was developed from, if it was.
    pub fn develop_source(&self) -> Option<&DevelopSource> {
        self.develop.as_ref()
    }

    /// Records (or forgets) the RAW source. Counts as a change of the document.
    pub fn set_develop_source(&mut self, source: Option<DevelopSource>) {
        self.develop = source.and_then(DevelopSource::sanitized);
        self.revision += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_is_cleaned_and_counts_as_a_change() {
        let mut d = Document::new(4, 4, 72.0);
        let r = d.revision();
        d.set_develop_source(Some(DevelopSource {
            path: "/photos/a.dng".into(),
            settings: vec![
                ("exposure".into(), 1.5),
                ("bad name!".into(), 1.0),
                ("nan".into(), f64::NAN),
            ],
        }));
        assert!(d.revision() > r);
        let s = d.develop_source().expect("kept");
        assert_eq!(s.settings, vec![("exposure".to_string(), 1.5)]);
        d.set_develop_source(Some(DevelopSource::default()));
        assert!(d.develop_source().is_none());
    }
}
