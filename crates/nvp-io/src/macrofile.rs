//! The macro file: JSON, one macro per file (`.nvpmacro`). Read with care: a file from someone
//! else must never make the program do more than the steps it lists, each checked.

use crate::IoError;
use nvp_core::{Adjustment, Filter, LayerTarget, Macro, MacroStep, ResizeTo};
use serde::{Deserialize, Serialize};

/// The file extension of a macro.
pub const EXTENSION: &str = "nvpmacro";
const FORMAT: &str = "norsevecpixel-macro";
const VERSION: u32 = 1;
/// Macro files are small; anything bigger is not one.
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_NAME: usize = 80;

#[derive(Serialize, Deserialize)]
struct FileRec {
    format: String,
    version: u32,
    name: String,
    steps: Vec<StepRec>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum StepRec {
    Adjust {
        kind: String,
        params: Vec<f32>,
    },
    LiveFilter {
        kind: String,
        params: Vec<f32>,
    },
    ApplyFilter {
        /// `None` = the top layer.
        layer: Option<String>,
        kind: String,
        params: Vec<f32>,
    },
    Flatten,
    Resize {
        mode: String,
        a: f32,
        b: f32,
        /// The resampling filter (`Resampler::code`); older files have none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<String>,
    },
    Flip {
        horizontal: bool,
    },
}

impl StepRec {
    fn of(step: &MacroStep) -> Self {
        match step {
            MacroStep::Adjust { kind, params } => StepRec::Adjust {
                kind: kind.clone(),
                params: params.clone(),
            },
            MacroStep::LiveFilter { kind, params } => StepRec::LiveFilter {
                kind: kind.clone(),
                params: params.clone(),
            },
            MacroStep::ApplyFilter {
                target,
                kind,
                params,
            } => StepRec::ApplyFilter {
                layer: match target {
                    LayerTarget::Top => None,
                    LayerTarget::Named(n) => Some(n.clone()),
                },
                kind: kind.clone(),
                params: params.clone(),
            },
            MacroStep::Flatten => StepRec::Flatten,
            MacroStep::Resize(to, how) => {
                let (mode, a, b) = match *to {
                    ResizeTo::LongSide(n) => ("long_side", n as f32, 0.0),
                    ResizeTo::Width(n) => ("width", n as f32, 0.0),
                    ResizeTo::Height(n) => ("height", n as f32, 0.0),
                    ResizeTo::Percent(p) => ("percent", p, 0.0),
                    ResizeTo::Exact(w, h) => ("exact", w as f32, h as f32),
                };
                StepRec::Resize {
                    mode: mode.into(),
                    a,
                    b,
                    filter: (*how != nvp_core::Resampler::Auto).then(|| how.code().to_string()),
                }
            }
            MacroStep::Flip { horizontal } => StepRec::Flip {
                horizontal: *horizontal,
            },
        }
    }

    /// The step, or why it cannot be trusted.
    fn into_step(self) -> Result<MacroStep, String> {
        Ok(match self {
            StepRec::Adjust { kind, params } => {
                Adjustment::from_params(&kind, &params)
                    .ok_or_else(|| format!("unknown adjustment \"{kind}\""))?;
                MacroStep::Adjust { kind, params }
            }
            StepRec::LiveFilter { kind, params } => {
                Filter::from_params(&kind, &params)
                    .ok_or_else(|| format!("unknown filter \"{kind}\""))?;
                MacroStep::LiveFilter { kind, params }
            }
            StepRec::ApplyFilter {
                layer,
                kind,
                params,
            } => {
                Filter::from_params(&kind, &params)
                    .ok_or_else(|| format!("unknown filter \"{kind}\""))?;
                MacroStep::ApplyFilter {
                    target: layer.map_or(LayerTarget::Top, LayerTarget::Named),
                    kind,
                    params,
                }
            }
            StepRec::Flatten => MacroStep::Flatten,
            StepRec::Resize { mode, a, b, filter } => {
                if !(a.is_finite() && b.is_finite() && a >= 0.0 && b >= 0.0) {
                    return Err("a resize step has a bad number".into());
                }
                let n = a.round() as u32;
                let how = match filter {
                    None => nvp_core::Resampler::Auto,
                    Some(code) => nvp_core::Resampler::from_code(&code)
                        .ok_or_else(|| format!("unknown resampling filter \"{code}\""))?,
                };
                MacroStep::Resize(
                    match mode.as_str() {
                        "long_side" => ResizeTo::LongSide(n),
                        "width" => ResizeTo::Width(n),
                        "height" => ResizeTo::Height(n),
                        "percent" => ResizeTo::Percent(a),
                        "exact" => ResizeTo::Exact(n, b.round() as u32),
                        other => return Err(format!("unknown resize mode \"{other}\"")),
                    },
                    how,
                )
            }
            StepRec::Flip { horizontal } => MacroStep::Flip { horizontal },
        })
    }
}

/// The text of a macro file.
pub fn to_json(m: &Macro) -> Result<String, IoError> {
    let rec = FileRec {
        format: FORMAT.into(),
        version: VERSION,
        name: m.name.clone(),
        steps: m.steps.iter().map(StepRec::of).collect(),
    };
    serde_json::to_string_pretty(&rec).map_err(|e| IoError::Corrupt(e.to_string()))
}

/// Reads a macro file. Every step is checked; a name is cleaned up.
pub fn from_json(text: &str) -> Result<Macro, IoError> {
    if text.len() > MAX_BYTES {
        return Err(IoError::Corrupt("the macro file is too big".into()));
    }
    let rec: FileRec = serde_json::from_str(text)
        .map_err(|e| IoError::Corrupt(format!("not a macro file: {e}")))?;
    if rec.format != FORMAT {
        return Err(IoError::Corrupt("not a macro file".into()));
    }
    if rec.version > VERSION {
        return Err(IoError::TooNew {
            file: rec.version,
            supported: VERSION,
        });
    }
    if rec.steps.len() > nvp_core::macros::MAX_STEPS {
        return Err(IoError::Corrupt("the macro has too many steps".into()));
    }
    let steps = rec
        .steps
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            s.into_step()
                .map_err(|why| IoError::Corrupt(format!("step {}: {why}", i + 1)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let name: String = rec
        .name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect();
    Ok(Macro {
        name: name.trim().to_string(),
        steps,
    })
}

pub fn save(path: &std::path::Path, m: &Macro) -> Result<(), IoError> {
    let text = to_json(m)?;
    nvp_core::atomicfile::write_bytes(path, text.as_bytes())?;
    Ok(())
}

pub fn load(path: &std::path::Path) -> Result<Macro, IoError> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_BYTES as u64 {
        return Err(IoError::Corrupt("the macro file is too big".into()));
    }
    from_json(&std::fs::read_to_string(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Macro {
        Macro {
            name: "Web photo".into(),
            steps: vec![
                MacroStep::Adjust {
                    kind: "brightness_contrast".into(),
                    params: Adjustment::default_for("brightness_contrast")
                        .unwrap()
                        .params(),
                },
                MacroStep::Resize(ResizeTo::LongSide(1600), nvp_core::Resampler::Lanczos),
                MacroStep::ApplyFilter {
                    target: LayerTarget::Named("Photo".into()),
                    kind: "unsharp_mask".into(),
                    params: Filter::default_for("unsharp_mask").unwrap().params(),
                },
                MacroStep::Flip { horizontal: true },
                MacroStep::Flatten,
            ],
        }
    }

    #[test]
    fn a_macro_survives_the_file() {
        let m = sample();
        let back = from_json(&to_json(&m).unwrap()).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn bad_files_are_refused_with_the_step_number() {
        assert!(from_json("not json").is_err());
        assert!(from_json(r#"{"format":"other","version":1,"name":"","steps":[]}"#).is_err());
        let newer = r#"{"format":"norsevecpixel-macro","version":99,"name":"","steps":[]}"#;
        assert!(matches!(from_json(newer), Err(IoError::TooNew { .. })));
        let bad = r#"{"format":"norsevecpixel-macro","version":1,"name":"x","steps":[
            {"op":"flatten"},{"op":"adjust","kind":"nope","params":[]}]}"#;
        let e = from_json(bad).unwrap_err().to_string();
        assert!(e.contains("step 2"), "{e}");
        let nan = r#"{"format":"norsevecpixel-macro","version":1,"name":"x","steps":[
            {"op":"resize","mode":"percent","a":-5,"b":0}]}"#;
        assert!(from_json(nan).is_err());
    }

    #[test]
    fn the_name_is_cleaned_and_too_many_steps_refused() {
        let m = from_json(
            "{\"format\":\"norsevecpixel-macro\",\"version\":1,\"name\":\"  A\\nB  \",\"steps\":[]}",
        )
        .unwrap();
        assert_eq!(m.name, "AB");
        let steps = vec![r#"{"op":"flatten"}"#; nvp_core::macros::MAX_STEPS + 1].join(",");
        let big = format!(
            r#"{{"format":"norsevecpixel-macro","version":1,"name":"x","steps":[{steps}]}}"#
        );
        assert!(from_json(&big).is_err());
    }
}
