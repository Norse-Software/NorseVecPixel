//! Channels: saved selections and spot channels, calculations between channels, and looking at
//! one colour channel.

use nvp_core::{CalcOp, SelectOp, Spot};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::channelsui::{Calc, Dest, PicChan, Source};

const CHANNEL: Param = Param::req(
    "channel",
    Ty::Int {
        min: 0,
        max: 100000,
    },
    "Channel id from channel_list.",
);
const SOURCE_HELP: &str = "red, green, blue, luminosity or transparency (of the whole picture), \
    selection, channel:ID, or layer:ID:red (also green, blue, luminosity, transparency)";

pub static SPECS: &[Spec] = &[
    Spec {
        name: "channel_list",
        group: Group::Read,
        summary: "List the extra channels (saved selections and spot channels).",
        help: "",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: channel_list,
    },
    Spec {
        name: "channel_add",
        group: Group::Edit,
        summary: "Make a channel from the selection, the picture, a layer, or an empty spot channel.",
        help: "from: selection (the current selection), picture (a colour channel of the whole \
               picture), layer (of one layer; give layer), or spot (empty, with an ink colour). \
               For picture and layer, kind says which colour (default luminosity). Returns the \
               channel id.",
        params: &[
            Param::req(
                "from",
                Ty::Enum(&["selection", "picture", "layer", "spot"]),
                "Where the channel comes from.",
            ),
            Param::opt("name", Ty::Str, "Channel name."),
            Param::opt(
                "kind",
                Ty::Enum(&["red", "green", "blue", "luminosity", "transparency"]),
                "Which colour, for picture and layer.",
            ),
            Param::opt("layer", Ty::Layer, "The layer, for from: layer."),
            Param::opt("color", Ty::Color, "Ink colour of a spot channel."),
            Param::opt(
                "solidity",
                Ty::Int { min: 0, max: 100 },
                "Ink solidity %, spot channels.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: channel_add,
    },
    Spec {
        name: "channel_load",
        group: Group::Edit,
        summary: "Use a channel as the selection.",
        help: "mode: replace, add, subtract or intersect with the current selection.",
        params: &[
            CHANNEL,
            Param::opt(
                "mode",
                Ty::Enum(&["replace", "add", "subtract", "intersect"]),
                "How it combines with the selection. Default replace.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: channel_load,
    },
    Spec {
        name: "channel_invert",
        group: Group::Edit,
        summary: "Invert a channel.",
        help: "",
        params: &[CHANNEL],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: channel_invert,
    },
    Spec {
        name: "channel_delete",
        group: Group::Edit,
        summary: "Delete a channel.",
        help: "",
        params: &[CHANNEL],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: channel_delete,
    },
    Spec {
        name: "channel_set",
        group: Group::Edit,
        summary: "Rename a channel or change its ink.",
        help: "Giving color or solidity makes it a spot channel; spot false makes it a plain one.",
        params: &[
            CHANNEL,
            Param::opt("name", Ty::Str, "New name."),
            Param::opt("spot", Ty::Bool, "Spot channel or not."),
            Param::opt("color", Ty::Color, "Ink colour."),
            Param::opt("solidity", Ty::Int { min: 0, max: 100 }, "Ink solidity %."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: channel_set,
    },
    Spec {
        name: "channel_calculate",
        group: Group::Edit,
        summary: "Combine two channels, colour channels or the selection into a new channel or the selection.",
        help: "a and b are sources: red, green, blue, luminosity or transparency (of the whole \
               picture), selection, channel:ID, or layer:ID:red (also green, blue, luminosity, \
               transparency). op: multiply, screen, add, subtract (a minus b), difference, \
               darken, lighten. into: channel (default; returns its id) or selection.",
        params: &[
            Param::req("a", Ty::Str, "First source."),
            Param::req("b", Ty::Str, "Second source."),
            Param::opt(
                "op",
                Ty::Enum(&[
                    "multiply",
                    "screen",
                    "add",
                    "subtract",
                    "difference",
                    "darken",
                    "lighten",
                ]),
                "Default multiply.",
            ),
            Param::opt("invert_a", Ty::Bool, "Invert the first."),
            Param::opt("invert_b", Ty::Bool, "Invert the second."),
            Param::opt(
                "into",
                Ty::Enum(&["channel", "selection"]),
                "Where the result goes.",
            ),
            Param::opt("name", Ty::Str, "Name of the new channel."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: channel_calculate,
    },
    Spec {
        name: "view_channel",
        group: Group::View,
        summary: "Look at one colour channel as grey, or back at the whole picture.",
        help: "Only changes how the program shows the picture (and render_screenshot); the \
               document and render_document are not affected.",
        params: &[Param::req(
            "channel",
            Ty::Enum(&["rgb", "red", "green", "blue", "lab_l", "lab_a", "lab_b"]),
            "What to show: a colour channel, or the CIE Lab lightness (lab_l) or a / b axis \
             (lab_a, lab_b; 0 is half grey) of the picture, as grey.",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: view_channel,
    },
];

fn parse_source(ui: &Ui, text: &str) -> Result<Source, ApiError> {
    let bad = || ApiError::new(format!("unknown source \"{text}\": {SOURCE_HELP}"));
    if let Some(k) = PicChan::from_code(text) {
        return Ok(Source::Picture(k));
    }
    if text == "selection" {
        return Ok(Source::Selection);
    }
    if let Some(id) = text.strip_prefix("channel:") {
        let id: u32 = id.parse().map_err(|_| bad())?;
        if ui.doc.channel(id).is_none() {
            return Err(ApiError::new(format!(
                "no channel {id}; channel_list shows them"
            )));
        }
        return Ok(Source::Channel(id));
    }
    if let Some(rest) = text.strip_prefix("layer:") {
        let (id, kind) = rest.split_once(':').ok_or_else(bad)?;
        let layer = super::value::resolve_layer(ui, &json!(id))?;
        return Ok(Source::Layer(
            layer,
            PicChan::from_code(kind).ok_or_else(bad)?,
        ));
    }
    Err(bad())
}

fn known(ui: &Ui, a: &Args) -> Result<u32, ApiError> {
    let id = a.int("channel").unwrap_or(0) as u32;
    if ui.doc.channel(id).is_none() {
        return Err(ApiError::new(format!(
            "no channel {id}; channel_list shows them"
        )));
    }
    Ok(id)
}

fn channel_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .doc
        .channels()
        .iter()
        .map(|c| {
            json!({
                "channel": c.id, "name": c.name,
                "spot": c.spot.map(|s| json!({"color": format!("#{:02x}{:02x}{:02x}", s.color[0], s.color[1], s.color[2]), "solidity": s.solidity})),
                "empty": c.mask.is_empty(),
            })
        })
        .collect();
    Ok(Out::json(json!({"channels": list})))
}

fn channel_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("").to_string();
    let kind = a
        .text("kind")
        .and_then(PicChan::from_code)
        .unwrap_or(PicChan::Luminosity);
    ui.message = None;
    let mut made = None;
    match a.text("from").unwrap_or("") {
        "selection" => ui.api_run(|ui| made = ui.selection_to_channel(&name))?,
        "picture" => ui.api_run(|ui| made = ui.picture_to_channel(kind, None, &name))?,
        "layer" => {
            let v = a
                .value("layer")
                .ok_or_else(|| ApiError::new("layer is required for from: layer"))?;
            let id = super::value::resolve_layer(ui, v)?;
            ui.api_run(|ui| made = ui.picture_to_channel(kind, Some(id), &name))?;
        }
        _ => {
            let c = a.color("color").unwrap_or([212, 175, 55, 255]);
            let sol = a.int("solidity").unwrap_or(100) as u8;
            ui.api_run(|ui| made = ui.add_spot_channel(&name, [c[0], c[1], c[2]], sol))?;
        }
    }
    made.map(|id| Out::json(json!({"channel": id})))
        .ok_or_else(|| {
            ApiError::new(
                ui.message
                    .take()
                    .unwrap_or_else(|| "no channel was made".into()),
            )
        })
}

fn channel_load(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = known(ui, a)?;
    let op = match a.text("mode").unwrap_or("replace") {
        "add" => SelectOp::Add,
        "subtract" => SelectOp::Subtract,
        "intersect" => SelectOp::Intersect,
        _ => SelectOp::Replace,
    };
    ui.api_run(|ui| ui.channel_to_selection(id, op))?;
    Ok(Out::ok("loaded"))
}

fn channel_invert(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = known(ui, a)?;
    ui.api_run(|ui| ui.invert_channel(id))?;
    Ok(Out::ok("inverted"))
}

fn channel_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = known(ui, a)?;
    ui.api_run(|ui| ui.delete_channel(id))?;
    Ok(Out::ok("deleted"))
}

fn channel_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = known(ui, a)?;
    let old = ui.doc.channel(id).and_then(|c| c.spot);
    let wants_spot = a
        .flag("spot")
        .unwrap_or(old.is_some() || a.has("color") || a.has("solidity"));
    let spot = wants_spot.then(|| {
        let base = old.unwrap_or(Spot {
            color: [212, 175, 55],
            solidity: 100,
        });
        let c = a.color("color").map_or(base.color, |c| [c[0], c[1], c[2]]);
        Spot {
            color: c,
            solidity: a.int("solidity").map_or(base.solidity, |v| v as u8),
        }
    });
    let name = a.text("name").map(str::to_string);
    ui.api_run(|ui| {
        if let Some(n) = &name {
            ui.rename_channel(id, n);
        }
        ui.set_channel_spot(id, spot);
    })?;
    Ok(Out::ok("changed"))
}

fn channel_calculate(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let calc = Calc {
        a: parse_source(ui, a.text("a").unwrap_or(""))?,
        invert_a: a.flag("invert_a").unwrap_or(false),
        b: parse_source(ui, a.text("b").unwrap_or(""))?,
        invert_b: a.flag("invert_b").unwrap_or(false),
        op: CalcOp::from_code(a.text("op").unwrap_or("multiply")).unwrap_or(CalcOp::Multiply),
        into: if a.text("into") == Some("selection") {
            Dest::Selection
        } else {
            Dest::NewChannel
        },
    };
    let name = a.text("name").unwrap_or("").to_string();
    ui.message = None;
    let mut result = Ok(());
    ui.api_run(|ui| result = ui.run_calculation(&calc, &name))?;
    result.map_err(ApiError::new)?;
    let id = (calc.into == Dest::NewChannel)
        .then_some(ui.channels_ui.selected)
        .flatten();
    Ok(Out::json(json!({"ok": true, "channel": id})))
}

fn view_channel(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    ui.channel_view = match a.text("channel").unwrap_or("rgb") {
        "red" => Some(0),
        "green" => Some(1),
        "blue" => Some(2),
        "lab_l" => Some(3),
        "lab_a" => Some(4),
        "lab_b" => Some(5),
        _ => None,
    };
    Ok(Out::ok("ok"))
}
