//! 3D look-up tables (`.cube` looks) as adjustment layers: Layer > New Adjustment Layer >
//! Look-up Table asks for a file, reads it and adds a `Lut3D` adjustment layer.

use std::path::Path;
use std::sync::Arc;

use nvp_core::{AddAdjustmentLayer, Adjustment};

use crate::app::Ui;

impl Ui {
    /// Reads the `.cube` file at `path` and adds an adjustment layer with its look (above the
    /// selection, like every adjustment layer). Returns a message for the status bar.
    pub fn add_lut_file(&mut self, path: &Path) -> Result<String, String> {
        let lut = nvp_io::cube::read_cube(path).map_err(|e| e.to_string())?;
        let name = if lut.title.is_empty() {
            path.file_stem().map_or_else(
                || "Look-up Table".to_string(),
                |s| s.to_string_lossy().into_owned(),
            )
        } else {
            lut.title.clone()
        };
        let size = lut.size;
        let adjustment = Adjustment::Lut3D {
            lut: Arc::new(lut),
            intensity: 1.0,
        };
        let layer_name = name.clone();
        let new = self
            .add_effect_layer("New adjustment layer", move |parent| {
                Box::new(AddAdjustmentLayer::new(parent, layer_name, adjustment))
            })
            .ok_or_else(|| "could not add the layer".to_string())?;
        self.note_new_effect_layer(new, true);
        Ok(format!(
            "Added the look \"{name}\" ({size} x {size} x {size})"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cube_file_becomes_an_adjustment_layer_that_undoes() {
        let dir = std::env::temp_dir().join(format!("nvp-lutui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("warm.cube");
        let mut lut = nvp_core::Lut3d::identity(3);
        lut.title = "Warm".into();
        std::fs::write(&path, nvp_io::cube::to_cube(&lut)).unwrap();
        let mut ui = Ui::demo();
        let before = ui.doc.walk().len();
        let msg = ui.add_lut_file(&path).unwrap();
        assert!(msg.contains("Warm"), "{msg}");
        assert!(ui.doc.walk().len() > before);
        let id = ui.selected.unwrap();
        assert!(matches!(
            ui.doc.adjustment(id),
            Some(Adjustment::Lut3D { .. })
        ));
        ui.undo();
        assert_eq!(ui.doc.walk().len(), before);
        // A bad file gives a message, not a layer.
        std::fs::write(&path, "LUT_1D_SIZE 4\n").unwrap();
        assert!(ui.add_lut_file(&path).unwrap_err().contains("1D"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
