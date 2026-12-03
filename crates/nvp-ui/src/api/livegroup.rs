//! Live groups: the group mode (how a group combines its children).

use nvp_core::GroupMode;
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const MODES: &[&str] = &[
    "normal",
    "mean",
    "median",
    "max",
    "min",
    "range",
    "sum",
    "stddev",
    "tone_blend",
];

pub static SPECS: &[Spec] = &[Spec {
    name: "layer_set_group_mode",
    group: Group::Edit,
    summary: "Make a group combine its children by a statistic (mean, median, max ...) or paint \
              them normally.",
    help: "Live groups treat their visible children as an image stack: each child is drawn alone \
           (with its own opacity, mask and blend mode), then at every pixel the children that \
           have something there are combined per colour channel in linear light. normal = \
           painted one over the other; mean, median, max, min; range = max - min; sum (clipped \
           to white); stddev; tone_blend = mean weighted by each child's opacity. The result's \
           alpha is the highest alpha of the children. At most the lowest 16 visible children \
           are combined; adjustment and filter layers inside the group act on the combined \
           picture. The group's own opacity, mask, blend mode and clipping work as usual. Use \
           median on aligned frames to remove passers-by, max for star trails, mean for noise. \
           One undo step; layer_describe shows the mode.",
    params: &[
        Param::req("layer", Ty::Layer, "The group."),
        Param::req("mode", Ty::Enum(MODES), "How the children are combined."),
    ],
    needs_doc: true,
    changes_doc: true,
    destructive: false,
    handler: layer_set_group_mode,
}];

fn layer_set_group_mode(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mode = a
        .text("mode")
        .and_then(GroupMode::from_code)
        .ok_or_else(|| ApiError::new("mode must be one of the listed names"))?;
    let mut result = Ok(0);
    ui.api_run(|ui| result = ui.set_group_mode(&[id], mode))?;
    let changed = result.map_err(ApiError::new)?;
    Ok(Out::json(json!({
        "layer": id.0,
        "group_mode": mode.code(),
        "changed": changed > 0,
    })))
}
