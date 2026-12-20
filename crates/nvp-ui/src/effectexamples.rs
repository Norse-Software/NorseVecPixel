//! The example animations of File > Open Example: ten small `.nvp` documents drawn by the
//! program itself (see `effectexamples_tests.rs` for the generator) and embedded in the binary.

use crate::app::Ui;

/// (id, title, the file).
pub const EXAMPLES: [(&str, &str, &[u8]); 10] = [
    (
        "title-animation",
        "Title animation",
        include_bytes!("../../../examples/effects/title-animation.nvp"),
    ),
    (
        "lower-third",
        "Lower third",
        include_bytes!("../../../examples/effects/lower-third.nvp"),
    ),
    (
        "logo-reveal",
        "Logo reveal",
        include_bytes!("../../../examples/effects/logo-reveal.nvp"),
    ),
    (
        "text-animators",
        "Text animators",
        include_bytes!("../../../examples/effects/text-animators.nvp"),
    ),
    (
        "shape-morph",
        "Shape morph",
        include_bytes!("../../../examples/effects/shape-morph.nvp"),
    ),
    (
        "camera-orbit",
        "Camera orbit",
        include_bytes!("../../../examples/effects/camera-orbit.nvp"),
    ),
    (
        "particles",
        "Particles",
        include_bytes!("../../../examples/effects/particles.nvp"),
    ),
    (
        "scene-transition",
        "Scene transition",
        include_bytes!("../../../examples/effects/scene-transition.nvp"),
    ),
    (
        "meme-animation",
        "Meme animation",
        include_bytes!("../../../examples/effects/meme-animation.nvp"),
    ),
    (
        "slideshow",
        "Slideshow",
        include_bytes!("../../../examples/effects/slideshow.nvp"),
    ),
];

impl Ui {
    /// Opens an example (by id) as a new unsaved document in the Effects persona.
    pub fn open_example(&mut self, id: &str) -> Result<(), String> {
        let (_, title, bytes) = EXAMPLES
            .iter()
            .find(|(i, _, _)| *i == id)
            .ok_or_else(|| format!("There is no example called '{id}'"))?;
        let doc = nvp_io::nvp::load_bytes(bytes).map_err(|e| format!("{title}: {e:?}"))?;
        self.replace_document(doc, None);
        let effects = crate::persona::Persona::Effects;
        self.persona = effects;
        self.tool = self
            .persona_tools(effects)
            .first()
            .copied()
            .unwrap_or_default();
        self.message = Some(format!(
            "Opened the example '{title}'. Press Space to play it."
        ));
        Ok(())
    }
}
