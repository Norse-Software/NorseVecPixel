//! Colour management for vector work: global colours, colour groups, Recolour Artwork, and
//! overrides of symbol instances.

use nvp_core::LayerId;
use nvp_core::recolour::{RecolourOp, colours_used_by};
use serde_json::json;

use super::value::parse_color;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const ID: Ty = Ty::Int {
    min: 1,
    max: 1_000_000,
};

pub static SPECS: &[Spec] = &[
    Spec {
        name: "swatch_global_list",
        group: Group::Read,
        summary: "List the document's global colours and colour groups.",
        help: "Global colours are swatches that shapes can follow: change one and every shape \
               that took its colour from it changes. Returns each global colour with its id, \
               name, colour and how many shapes follow it, and each colour group with its \
               colours.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: swatch_global_list,
    },
    Spec {
        name: "swatch_set_global",
        group: Group::Edit,
        summary: "Make a global colour, or change one (every shape that follows it changes too).",
        help: "Without id a new global colour is made from color (and name). With id the colour \
               (and/or name) of that global colour is changed and every shape whose fill or \
               outline still has its old colour and was linked to it changes with it, in one \
               undo step. A shape you gave another colour meanwhile stays as it is. Returns \
               the id and how many shapes changed.",
        params: &[
            Param::opt(
                "id",
                ID,
                "An existing global colour (from swatch_global_list).",
            ),
            Param::opt(
                "color",
                Ty::Color,
                "The colour (#rrggbb; alpha is ignored).",
            ),
            Param::opt("name", Ty::Str, "The name."),
            Param::opt(
                "spot",
                Ty::Bool,
                "true = a spot colour: printed with its own ink, named like the colour (a \
                 Separation colour space in PDF export); false = a process colour.",
            ),
            Param::opt(
                "spot_cmyk",
                Ty::Numbers,
                "The spot ink's CMYK alternate as four percentages 0..100 (from the ink maker); \
                 without it the alternate is worked out from the colour. Implies spot: true.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: swatch_set_global,
    },
    Spec {
        name: "swatch_delete_global",
        group: Group::Edit,
        summary: "Delete a global colour. Shapes keep their colour but stop following it.",
        help: "",
        params: &[Param::req("id", ID, "The global colour.")],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: swatch_delete_global,
    },
    Spec {
        name: "swatch_apply_global",
        group: Group::Edit,
        summary: "Give shapes a global colour as their fill and/or outline, linked to it.",
        help: "The shapes follow the global colour from now on (see swatch_set_global). The \
               alpha of their current colour is kept. An outline is added when a shape has \
               none and target includes it.",
        params: &[
            Param::req("id", ID, "The global colour."),
            Param::req("layers", Ty::Layers, "The shape layers."),
            Param::opt(
                "target",
                Ty::Enum(&["fill", "stroke", "both"]),
                "What gets the colour (default fill).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: swatch_apply_global,
    },
    Spec {
        name: "colour_group_add",
        group: Group::Edit,
        summary: "Make a named colour group (a list of colours to recolour with).",
        help: "Give colors as #rrggbb texts, or leave them out and use from_layers to take the \
               colours the given shapes use. At most 64 colours per group, 50 groups. Returns \
               the id.",
        params: &[
            Param::req("name", Ty::Str, "The name."),
            Param::opt("colors", Ty::Strings, "Colours as #rrggbb."),
            Param::opt(
                "from_layers",
                Ty::Layers,
                "Shape layers whose colours fill the group.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: colour_group_add,
    },
    Spec {
        name: "colour_group_set",
        group: Group::Edit,
        summary: "Rename, change the colours of, move or delete a colour group.",
        help: "Only what you give changes. move shifts the group in the list by that many places \
               (negative = up). delete removes the group.",
        params: &[
            Param::req("id", ID, "The group (from swatch_global_list)."),
            Param::opt("name", Ty::Str, "The new name."),
            Param::opt(
                "colors",
                Ty::Strings,
                "All the colours of the group, #rrggbb.",
            ),
            Param::opt(
                "move",
                Ty::Int { min: -50, max: 50 },
                "Places to move it in the list.",
            ),
            Param::opt("delete", Ty::Bool, "Delete the group."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: colour_group_set,
    },
    Spec {
        name: "recolour",
        group: Group::Edit,
        summary: "Recolour artwork: change, shift, randomise or map the colours of shapes.",
        help: "mode replace changes the listed colours (replace: [\"#ff0000>#00aa00\", ...]); \
               shift moves hue (degrees), saturation and lightness (-1..1) of every colour; \
               random gives each distinct colour a random member of a colour group (same seed, \
               same result); map gives each colour the perceptually nearest (CIEDE2000) member \
               of the group. Works on layers, else the selected shapes, else every shape. \
               Solid fills and outlines and gradient stops are recoloured, alpha stays; \
               patterns are left alone. With preview true nothing is changed and the new \
               colours are only listed. One undo step. Returns the shapes changed and the \
               colour mapping.",
        params: &[
            Param::req(
                "mode",
                Ty::Enum(&["replace", "shift", "random", "map"]),
                "What to do.",
            ),
            Param::opt(
                "layers",
                Ty::Layers,
                "Shape layers (default: selected, else all).",
            ),
            Param::opt(
                "replace",
                Ty::Strings,
                "replace: pairs written \"#from>#to\".",
            ),
            Param::opt(
                "hue",
                Ty::Num {
                    min: -360.0,
                    max: 360.0,
                },
                "shift: degrees.",
            ),
            Param::opt(
                "saturation",
                Ty::Num {
                    min: -1.0,
                    max: 1.0,
                },
                "shift: added to the saturation.",
            ),
            Param::opt(
                "lightness",
                Ty::Num {
                    min: -1.0,
                    max: 1.0,
                },
                "shift: added to the lightness.",
            ),
            Param::opt("group", ID, "random and map: the colour group."),
            Param::opt(
                "seed",
                Ty::Int {
                    min: 0,
                    max: 1_000_000_000,
                },
                "random: the seed (default 0).",
            ),
            Param::opt("preview", Ty::Bool, "Only report what would change."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: recolour,
    },
    Spec {
        name: "recolour_colours",
        group: Group::Read,
        summary: "List the distinct colours the given shapes (default all) use.",
        help: "Solid fills and outlines and gradient stops, in order of first use, as #rrggbb.",
        params: &[Param::opt(
            "layers",
            Ty::Layers,
            "Shape layers (default: selected, else all).",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: recolour_colours,
    },
    Spec {
        name: "symbol_override_set",
        group: Group::Edit,
        summary: "Give one symbol instance its own fill colour or text for a layer of the master.",
        help: "layer is the layer INSIDE the instance (the copy of the master's shape or text). \
               fill (a colour) replaces that shape's fill; text replaces that text's words. \
               Both survive symbol_update. reset true removes the override and shows the \
               master's again. Everything else (outline, fonts, positions ...) cannot be \
               overridden and is taken from the master at every update.",
        params: &[
            Param::req("layer", Ty::Layer, "A shape or text inside the instance."),
            Param::opt("fill", Ty::Color, "The fill colour for a shape."),
            Param::opt("text", Ty::Str, "The words for a text."),
            Param::opt("reset", Ty::Bool, "Remove the override."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: symbol_override_set,
    },
    Spec {
        name: "symbol_override_list",
        group: Group::Read,
        summary: "List the overrides of a symbol instance and which layers can be overridden.",
        help: "Give any layer of the instance. Returns, for each shape or text of the master, \
               the layer inside the instance and its override, if any.",
        params: &[Param::req(
            "layer",
            Ty::Layer,
            "An instance or a layer inside one.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: symbol_override_list,
    },
];

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn colours_arg(list: &[&str]) -> Result<Vec<[u8; 3]>, ApiError> {
    list.iter()
        .map(|t| {
            parse_color(t)
                .map(|c| [c[0], c[1], c[2]])
                .ok_or_else(|| ApiError::new(format!("\"{t}\" is not a colour like #ff8800")))
        })
        .collect()
}

fn book_json(ui: &Ui) -> serde_json::Value {
    let book = ui.doc.colour_book();
    json!({
        "globals": book.globals.iter().map(|g| json!({
            "id": g.id, "name": g.name, "color": hex(g.rgb),
            "shapes": ui.shapes_using_global(g.id),
            "spot": g.spot.is_some(),
            "spot_cmyk": g.spot.and_then(|s| s.cmyk).map(|c| c.map(|v| (v * 1000.0).round() / 10.0)),
        })).collect::<Vec<_>>(),
        "groups": book.groups.iter().map(|g| json!({
            "id": g.id, "name": g.name,
            "colors": g.colours.iter().map(|c| hex(*c)).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn swatch_global_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    Ok(Out::json(book_json(ui)))
}

fn global_known(ui: &Ui, id: u32) -> Result<(), ApiError> {
    if ui.doc.colour_book().global(id).is_none() {
        return Err(ApiError::new(format!(
            "no global colour {id}; swatch_global_list shows them"
        )));
    }
    Ok(())
}

/// The `spot`/`spot_cmyk` arguments: `None` = not given, `Some(None)` = make it a process
/// colour, `Some(Some(ink))` = a spot colour.
fn spot_arg(a: &Args) -> Result<Option<Option<nvp_core::SpotInk>>, ApiError> {
    let cmyk = match a.numbers("spot_cmyk") {
        None => None,
        Some(v) if v.len() == 4 && v.iter().all(|x| (0.0..=100.0).contains(x)) => {
            Some([v[0], v[1], v[2], v[3]].map(|x| (x / 100.0) as f32))
        }
        Some(_) => {
            return Err(ApiError::new(
                "spot_cmyk is four percentages 0..100 (cyan, magenta, yellow, black)",
            ));
        }
    };
    Ok(match (a.flag("spot"), cmyk) {
        (Some(false), Some(_)) => {
            return Err(ApiError::new("spot_cmyk needs spot: true (or no spot)"));
        }
        (Some(false), None) => Some(None),
        (_, Some(c)) => Some(Some(nvp_core::SpotInk { cmyk: Some(c) })),
        (Some(true), None) => Some(Some(nvp_core::SpotInk::default())),
        (None, None) => None,
    })
}

fn swatch_set_global(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let colour = a.color("color").map(|c| [c[0], c[1], c[2]]);
    let name = a.text("name").map(str::to_string);
    let Some(id) = a.int("id").map(|i| i as u32) else {
        let rgb = colour.ok_or_else(|| ApiError::new("give color for a new global colour"))?;
        let spot = spot_arg(a)?;
        let mut made = None;
        ui.api_run(|ui| {
            made = ui.add_global_colour(name.as_deref().unwrap_or(""), rgb);
            if let (Some(id), Some(s)) = (made, spot) {
                ui.set_global_spot(id, s);
            }
        })?;
        let id =
            made.ok_or_else(|| ApiError::new("the document keeps at most 200 global colours"))?;
        return Ok(Out::json(json!({"id": id, "shapes_changed": 0})));
    };
    global_known(ui, id)?;
    let spot = spot_arg(a)?;
    if colour.is_none() && name.is_none() && spot.is_none() {
        return Err(ApiError::new("give color, name and/or spot to change"));
    }
    let mut changed = 0;
    let mut err = None;
    ui.api_run(|ui| {
        if let Some(n) = &name {
            ui.rename_global_colour(id, n);
        }
        if let Some(s) = spot {
            ui.set_global_spot(id, s);
        }
        if let Some(rgb) = colour {
            match ui.edit_global_colour(id, rgb) {
                Ok(n) => changed = n,
                Err(e) => err = Some(e),
            }
        }
    })?;
    if let Some(e) = err {
        return Err(ApiError::new(e));
    }
    Ok(Out::json(json!({"id": id, "shapes_changed": changed})))
}

fn swatch_delete_global(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    global_known(ui, id)?;
    ui.api_run(|ui| ui.delete_global_colour(id))?;
    Ok(Out::ok("deleted"))
}

fn swatch_apply_global(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    global_known(ui, id)?;
    let layers = a.layers(ui, "layers")?;
    let shapes: Vec<LayerId> = layers
        .into_iter()
        .filter(|&l| ui.doc.vector(l).is_some())
        .collect();
    if shapes.is_empty() {
        return Err(ApiError::new("none of the layers is a shape layer"));
    }
    let (fill, stroke) = match a.text("target").unwrap_or("fill") {
        "stroke" => (false, true),
        "both" => (true, true),
        _ => (true, false),
    };
    let cmd = ui
        .apply_global_command(&shapes, id, fill, stroke)
        .map_err(ApiError::new)?;
    let n = match cmd {
        Some(c) => {
            ui.api_apply(c)?;
            shapes.len()
        }
        None => 0,
    };
    Ok(Out::json(json!({"shapes": n})))
}

fn colour_group_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let mut colours = match a.strings("colors") {
        Some(list) => colours_arg(&list)?,
        None => Vec::new(),
    };
    if a.has("from_layers") {
        let ids = a.layers(ui, "from_layers")?;
        for c in ui.colours_in(&ids) {
            if !colours.contains(&c) {
                colours.push(c);
            }
        }
    }
    let name = a.text("name").unwrap_or("").to_string();
    let mut made = None;
    ui.api_run(|ui| made = ui.add_colour_group(&name, colours))?;
    let id = made.ok_or_else(|| ApiError::new("the document keeps at most 50 colour groups"))?;
    Ok(Out::json(json!({"id": id})))
}

fn colour_group_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    if ui.doc.colour_book().group(id).is_none() {
        return Err(ApiError::new(format!(
            "no colour group {id}; swatch_global_list shows them"
        )));
    }
    let colours = match a.strings("colors") {
        Some(list) => Some(colours_arg(&list)?),
        None => None,
    };
    let name = a.text("name").map(str::to_string);
    let by = a.int("move").unwrap_or(0) as i32;
    let delete = a.flag("delete").unwrap_or(false);
    ui.api_run(|ui| {
        if delete {
            ui.delete_colour_group(id);
            return;
        }
        if let Some(n) = &name {
            ui.rename_colour_group(id, n);
        }
        if let Some(c) = colours {
            ui.set_colour_group(id, c);
        }
        if by != 0 {
            ui.move_colour_group(id, by);
        }
    })?;
    Ok(Out::ok("changed"))
}

fn scope(ui: &mut Ui, a: &Args) -> Result<Vec<LayerId>, ApiError> {
    let ids = if a.has("layers") {
        a.layers(ui, "layers")?
            .into_iter()
            .filter(|&l| ui.doc.vector(l).is_some())
            .collect()
    } else {
        ui.recolour_scope(false)
    };
    if ids.is_empty() {
        return Err(ApiError::new("there are no shape layers to work on"));
    }
    Ok(ids)
}

fn recolour_colours(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = scope(ui, a)?;
    let colours: Vec<String> = ui.colours_in(&ids).into_iter().map(hex).collect();
    Ok(Out::json(json!({"shapes": ids.len(), "colors": colours})))
}

fn recolour(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = scope(ui, a)?;
    let group = || -> Result<Vec<[u8; 3]>, ApiError> {
        let gid = a
            .int("group")
            .ok_or_else(|| ApiError::new("this mode needs group (a colour group id)"))?
            as u32;
        ui.doc
            .colour_book()
            .group(gid)
            .map(|g| g.colours.clone())
            .ok_or_else(|| ApiError::new(format!("no colour group {gid}")))
    };
    let op = match a.text("mode").unwrap_or("") {
        "replace" => {
            let pairs = a
                .strings("replace")
                .ok_or_else(|| ApiError::new("replace mode needs replace: [\"#from>#to\"]"))?;
            let mut out = Vec::new();
            for p in pairs {
                let (f, t) = p.split_once('>').ok_or_else(|| {
                    ApiError::new(format!("\"{p}\" is not written \"#from>#to\""))
                })?;
                let c = colours_arg(&[f.trim(), t.trim()])?;
                out.push((c[0], c[1]));
            }
            RecolourOp::Replace(out)
        }
        "shift" => RecolourOp::Shift {
            hue: a.num("hue").unwrap_or(0.0) as f32,
            saturation: a.num("saturation").unwrap_or(0.0) as f32,
            lightness: a.num("lightness").unwrap_or(0.0) as f32,
        },
        "random" => RecolourOp::Randomise {
            group: group()?,
            seed: a.int("seed").unwrap_or(0) as u64,
        },
        "map" => RecolourOp::Map { group: group()? },
        other => return Err(ApiError::new(format!("unknown mode \"{other}\""))),
    };
    let used = colours_used_by(ids.iter().filter_map(|&l| ui.doc.vector(l)));
    let mapping: Vec<_> = op
        .mapping(&used)
        .into_iter()
        .map(|(f, t)| json!({"from": hex(f), "to": hex(t)}))
        .collect();
    if a.flag("preview").unwrap_or(false) {
        return Ok(Out::json(
            json!({"preview": true, "mapping": mapping, "shapes": 0}),
        ));
    }
    let cmd = ui.recolour_command(&ids, &op).map_err(ApiError::new)?;
    let before: Vec<_> = ids.iter().map(|&l| ui.doc.vector(l).cloned()).collect();
    if let Some(c) = cmd {
        ui.api_apply(c)?;
    }
    let changed = ids
        .iter()
        .zip(before)
        .filter(|(l, b)| ui.doc.vector(**l) != b.as_ref())
        .count();
    Ok(Out::json(json!({"shapes": changed, "mapping": mapping})))
}

fn instance_of(ui: &Ui, layer: LayerId) -> Result<(LayerId, u32), ApiError> {
    let inst = ui
        .instance_of_layer(layer)
        .ok_or_else(|| ApiError::new(format!("layer {} is not in a symbol instance", layer.0)))?;
    let sym = ui
        .doc
        .instance_symbol(inst)
        .ok_or_else(|| ApiError::new("not an instance"))?;
    Ok((inst, sym))
}

fn symbol_override_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let (inst, _) = instance_of(ui, layer)?;
    if layer == inst {
        return Err(ApiError::new(
            "give the shape or text INSIDE the instance, not the instance group",
        ));
    }
    let path = ui
        .doc
        .path_below(inst, layer)
        .ok_or_else(|| ApiError::new("the layer is not inside the instance"))?;
    let reset = a.flag("reset").unwrap_or(false);
    let fill = a.color("fill");
    let text = a.text("text").map(str::to_string);
    if !reset && fill.is_none() && text.is_none() {
        return Err(ApiError::new("give fill, text or reset"));
    }
    let (f, t) = if reset {
        (Some(None), Some(None))
    } else {
        (fill.map(Some), text.map(Some))
    };
    let (f, t) = if ui.doc.vector(layer).is_some() {
        (f, None)
    } else if ui.doc.text(layer).is_some() {
        (None, t)
    } else {
        return Err(ApiError::new("only shapes and texts can be overridden"));
    };
    if f.is_none() && t.is_none() {
        return Err(ApiError::new("a shape takes fill, a text takes text"));
    }
    let (_, sym) = instance_of(ui, layer)?;
    let cmds = ui
        .build_override_step(inst, &path, f, t, sym)
        .map_err(ApiError::new)?;
    ui.api_apply(Box::new(nvp_core::Batch::new(
        "Override symbol instance",
        cmds,
    )))?;
    Ok(Out::ok("changed"))
}

fn symbol_override_list(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let (inst, sym) = instance_of(ui, layer)?;
    let list: Vec<_> = ui
        .overridable(sym)
        .into_iter()
        .map(|t| {
            let copy = ui.doc.layer_at_path(inst, &t.path);
            let ov = ui
                .doc
                .overrides_of(inst)
                .into_iter()
                .find(|o| o.path == t.path);
            json!({
                "layer": copy.map(|l| l.0),
                "name": t.name,
                "kind": if t.shape { "shape" } else { "text" },
                "fill": ov.and_then(|o| o.fill).map(|c| format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])),
                "text": ov.and_then(|o| o.text.clone()),
            })
        })
        .collect();
    Ok(Out::json(
        json!({"instance": inst.0, "symbol": sym, "layers": list}),
    ))
}
