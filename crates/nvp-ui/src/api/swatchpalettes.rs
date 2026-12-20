//! The person's own swatch palettes (`swatches.rs`): named colour lists kept in the program's
//! configuration folder, so they show up in every document. Palettes are addressed by name only,
//! never by path, and nothing here changes the open document.

use serde_json::json;

use super::value::parse_color;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::swatches::hex;

const NAME: Param = Param::req(
    "name",
    Ty::Str,
    "The palette's name, as swatch_palette_list shows it (case does not matter).",
);
const NAME_OPT: Param = Param::opt(
    "name",
    Ty::Str,
    "The palette's name (case does not matter). Default: the chosen palette.",
);
const COLOURS: Param = Param::req("colors", Ty::Strings, "Colours as #rrggbb.");

pub static SPECS: &[Spec] = &[
    Spec {
        name: "swatch_palette_list",
        group: Group::Read,
        summary: "List the person's own swatch palettes and the chosen one.",
        help: "These palettes are kept in the program's configuration folder and are the same \
               in every document (unlike the document's colour groups, see \
               swatch_global_list). Each entry has the name and the number of colours.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: swatch_palette_list,
    },
    Spec {
        name: "swatch_palette_get",
        group: Group::Read,
        summary: "The colours of one of the person's swatch palettes.",
        help: "",
        params: &[NAME_OPT],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: swatch_palette_get,
    },
    Spec {
        name: "swatch_palette_create",
        group: Group::Settings,
        summary: "Make a new swatch palette, empty, from colours, from a document colour group \
                  or as a copy of another palette.",
        help: "The name must not be taken (case does not matter) and is cut to 60 characters. \
               At most 100 palettes, 240 colours each; a colour given twice is kept once. \
               Give at most one of colors, from_group and copy_of. The new palette is not \
               chosen unless select is true. Returns its name.",
        params: &[
            NAME,
            Param::opt("colors", Ty::Strings, "Colours as #rrggbb."),
            Param::opt(
                "from_group",
                Ty::Int {
                    min: 1,
                    max: 1_000_000,
                },
                "A colour group of the open document (id from swatch_global_list) whose \
                 colours fill the palette.",
            ),
            Param::opt("copy_of", Ty::Str, "The name of a palette to copy."),
            Param::opt("select", Ty::Bool, "Choose the new palette. Default false."),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: swatch_palette_create,
    },
    Spec {
        name: "swatch_palette_rename",
        group: Group::Settings,
        summary: "Rename one of the person's swatch palettes.",
        help: "The new name must not be taken by another palette.",
        params: &[
            NAME,
            Param::req("new_name", Ty::Str, "The new name (at most 60 characters)."),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: swatch_palette_rename,
    },
    Spec {
        name: "swatch_palette_delete",
        group: Group::Settings,
        summary: "Delete one of the person's swatch palettes for good.",
        help: "Its file is removed from the configuration folder; this cannot be undone. The \
               last palette cannot be deleted.",
        params: &[NAME],
        needs_doc: false,
        changes_doc: false,
        destructive: true,
        handler: swatch_palette_delete,
    },
    Spec {
        name: "swatch_palette_select",
        group: Group::Settings,
        summary: "Choose the swatch palette the Swatches panel and the colour pickers show.",
        help: "The choice is remembered for the next start.",
        params: &[NAME],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: swatch_palette_select,
    },
    Spec {
        name: "swatch_palette_add_colours",
        group: Group::Settings,
        summary: "Add colours at the end of a swatch palette.",
        help: "Colours already in the palette are skipped, and nothing is added past 240 \
               colours. Returns how many were added.",
        params: &[NAME_OPT, COLOURS],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: swatch_palette_add_colours,
    },
    Spec {
        name: "swatch_palette_remove_colours",
        group: Group::Settings,
        summary: "Remove colours from a swatch palette.",
        help: "Colours that are not in the palette are ignored. Returns how many were removed.",
        params: &[NAME_OPT, COLOURS],
        needs_doc: false,
        changes_doc: false,
        destructive: true,
        handler: swatch_palette_remove_colours,
    },
];

fn colours_arg(list: &[&str]) -> Result<Vec<[u8; 3]>, ApiError> {
    list.iter()
        .map(|t| {
            parse_color(t)
                .map(|c| [c[0], c[1], c[2]])
                .ok_or_else(|| ApiError::new(format!("\"{t}\" is not a colour like #ff8800")))
        })
        .collect()
}

/// The palette called `name`, or an error listing the palettes.
fn find(ui: &Ui, name: &str) -> Result<usize, ApiError> {
    ui.swatches.find(name).ok_or_else(|| {
        let names: Vec<&str> = ui
            .swatches
            .palettes()
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        ApiError::new(format!(
            "no palette called \"{}\"; the palettes are: {}",
            name.chars().take(80).collect::<String>(),
            names.join(", ")
        ))
    })
}

fn target(ui: &Ui, a: &Args) -> Result<usize, ApiError> {
    match a.text("name") {
        Some(n) => find(ui, n),
        None => Ok(ui.swatches.active_index()),
    }
}

fn swatch_palette_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<serde_json::Value> = ui
        .swatches
        .palettes()
        .iter()
        .map(|p| json!({"name": p.name, "colours": p.colors.len()}))
        .collect();
    Ok(Out::json(json!({
        "palettes": list,
        "chosen": ui.swatches.active().name,
    })))
}

fn swatch_palette_get(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let i = target(ui, a)?;
    let p = &ui.swatches.palettes()[i];
    Ok(Out::json(json!({
        "name": p.name,
        "colors": p.colors.iter().map(|c| hex(*c)).collect::<Vec<_>>(),
        "chosen": i == ui.swatches.active_index(),
    })))
}

fn swatch_palette_create(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let sources = ["colors", "from_group", "copy_of"]
        .iter()
        .filter(|k| a.has(k))
        .count();
    if sources > 1 {
        return Err(ApiError::new(
            "give at most one of colors, from_group and copy_of",
        ));
    }
    let colours = if let Some(list) = a.strings("colors") {
        colours_arg(&list)?
    } else if let Some(id) = a.int("from_group") {
        if !ui.has_document {
            return Err(ApiError::new("from_group needs an open document"));
        }
        ui.doc
            .colour_book()
            .group(id as u32)
            .map(|g| g.colours.clone())
            .ok_or_else(|| {
                ApiError::new(format!(
                    "no colour group {id}; swatch_global_list shows them"
                ))
            })?
    } else if let Some(other) = a.text("copy_of") {
        let i = find(ui, other)?;
        ui.swatches.palettes()[i].colors.clone()
    } else {
        Vec::new()
    };
    let i = ui
        .swatches
        .create(a.text("name").unwrap_or(""), colours)
        .map_err(ApiError::new)?;
    if a.flag("select").unwrap_or(false) {
        ui.select_swatch_palette(i);
    }
    let p = &ui.swatches.palettes()[i];
    Ok(Out::json(
        json!({"name": p.name, "colours": p.colors.len()}),
    ))
}

fn swatch_palette_rename(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let i = find(ui, a.text("name").unwrap_or(""))?;
    let i = ui
        .rename_swatch_palette(i, a.text("new_name").unwrap_or(""))
        .map_err(ApiError::new)?;
    Ok(Out::json(json!({"name": ui.swatches.palettes()[i].name})))
}

fn swatch_palette_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let i = find(ui, a.text("name").unwrap_or(""))?;
    ui.delete_swatch_palette(i).map_err(ApiError::new)?;
    Ok(Out::json(
        json!({"ok": true, "chosen": ui.swatches.active().name}),
    ))
}

fn swatch_palette_select(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let i = find(ui, a.text("name").unwrap_or(""))?;
    ui.select_swatch_palette(i);
    Ok(Out::json(json!({"chosen": ui.swatches.active().name})))
}

fn swatch_palette_add_colours(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let i = target(ui, a)?;
    let colours = colours_arg(&a.strings("colors").unwrap_or_default())?;
    let added = colours
        .into_iter()
        .filter(|c| ui.swatches.add_to(i, *c))
        .count();
    Ok(Out::json(json!({
        "added": added,
        "colours": ui.swatches.palettes()[i].colors.len(),
    })))
}

fn swatch_palette_remove_colours(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let i = target(ui, a)?;
    let colours = colours_arg(&a.strings("colors").unwrap_or_default())?;
    let mut removed = 0;
    for c in colours {
        if let Some(at) = ui.swatches.palettes()[i]
            .colors
            .iter()
            .position(|x| *x == c)
            && ui.swatches.remove_from(i, at)
        {
            removed += 1;
        }
    }
    Ok(Out::json(json!({
        "removed": removed,
        "colours": ui.swatches.palettes()[i].colors.len(),
    })))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::api::host::test_link;
    use crate::app::Ui;

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    fn ui() -> Ui {
        let mut ui = Ui::demo();
        test_link(&mut ui);
        ui
    }

    #[test]
    fn palettes_are_made_listed_chosen_edited_renamed_and_deleted_by_name() {
        let mut ui = ui();
        let list = call(&mut ui, "swatch_palette_list", json!({})).expect("list");
        assert_eq!(list["chosen"], "My Swatches");
        assert_eq!(list["palettes"].as_array().map(Vec::len), Some(1));

        let made = call(
            &mut ui,
            "swatch_palette_create",
            json!({"name": "Autumn", "colors": ["#aa3311", "#ffcc00", "#AA3311"], "select": true}),
        )
        .expect("create");
        assert_eq!(made["colours"], 2);
        assert_eq!(ui.swatches.active().name, "Autumn");
        assert_eq!(ui.palette, crate::colorui::OWN_PALETTE);
        assert_eq!(ui.settings.swatch_palette, "autumn");

        let added = call(
            &mut ui,
            "swatch_palette_add_colours",
            json!({"colors": ["#010203", "#ffcc00"]}),
        )
        .expect("add");
        assert_eq!(added["added"], 1);
        let removed = call(
            &mut ui,
            "swatch_palette_remove_colours",
            json!({"name": "autumn", "colors": ["#aa3311", "#123456"]}),
        )
        .expect("remove");
        assert_eq!(removed["removed"], 1);
        let got = call(&mut ui, "swatch_palette_get", json!({})).expect("get");
        assert_eq!(got["colors"], json!(["#ffcc00", "#010203"]));
        assert_eq!(got["chosen"], true);

        let copy = call(
            &mut ui,
            "swatch_palette_create",
            json!({"name": "Winter", "copy_of": "AUTUMN"}),
        )
        .expect("copy");
        assert_eq!(copy["colours"], 2);
        assert_eq!(ui.swatches.active().name, "Autumn", "not chosen");

        call(
            &mut ui,
            "swatch_palette_rename",
            json!({"name": "winter", "new_name": "Frost"}),
        )
        .expect("rename");
        assert!(ui.swatches.find("Frost").is_some());
        call(&mut ui, "swatch_palette_select", json!({"name": "frost"})).expect("select");
        assert_eq!(ui.swatches.active().name, "Frost");
        assert_eq!(
            ui.settings.swatch_palette, "winter",
            "the file keeps its slug"
        );

        let del = call(&mut ui, "swatch_palette_delete", json!({"name": "Frost"})).expect("del");
        assert_ne!(del["chosen"], "Frost");
        call(&mut ui, "swatch_palette_delete", json!({"name": "Autumn"})).expect("del");
        let last = call(
            &mut ui,
            "swatch_palette_delete",
            json!({"name": "My Swatches"}),
        );
        assert!(last.unwrap_err().contains("last palette"));
        assert_eq!(ui.history.len(), 0, "the document is untouched");
    }

    #[test]
    fn a_document_colour_group_becomes_a_global_palette() {
        let mut ui = ui();
        let id = call(
            &mut ui,
            "colour_group_add",
            json!({"name": "Brand", "colors": ["#102030", "#405060"]}),
        )
        .expect("group")["id"]
            .as_u64()
            .expect("id") as u32;
        call(
            &mut ui,
            "swatch_palette_create",
            json!({"name": "Brand", "from_group": id}),
        )
        .expect("from group");
        let got = call(&mut ui, "swatch_palette_get", json!({"name": "brand"})).expect("get");
        assert_eq!(got["colors"], json!(["#102030", "#405060"]));

        // The panel's button: the name is made free with a number and the palette is chosen.
        let i = ui.palette_from_colour_group(id).expect("button");
        assert_eq!(ui.swatches.palettes()[i].name, "Brand 2");
        assert_eq!(ui.swatches.active_index(), i);
        assert!(ui.palette_from_colour_group(9999).is_err());
    }

    #[test]
    fn hostile_arguments_are_refused_with_reasons() {
        let mut ui = ui();
        for (cmd, args, want) in [
            ("swatch_palette_create", json!({"name": ""}), "needs a name"),
            (
                "swatch_palette_create",
                json!({"name": "\n\t\u{0}"}),
                "needs a name",
            ),
            (
                "swatch_palette_create",
                json!({"name": "My swatches"}),
                "already",
            ),
            (
                "swatch_palette_create",
                json!({"name": "X", "colors": ["red"]}),
                "not a colour",
            ),
            (
                "swatch_palette_create",
                json!({"name": "X", "colors": ["#ffffff"], "copy_of": "My Swatches"}),
                "at most one",
            ),
            (
                "swatch_palette_create",
                json!({"name": "X", "from_group": 77}),
                "no colour group",
            ),
            (
                "swatch_palette_create",
                json!({"name": "X", "copy_of": "../../etc/passwd"}),
                "no palette",
            ),
            (
                "swatch_palette_get",
                json!({"name": "/etc/passwd"}),
                "no palette",
            ),
            (
                "swatch_palette_select",
                json!({"name": "nope"}),
                "no palette",
            ),
            (
                "swatch_palette_rename",
                json!({"name": "My Swatches", "new_name": " "}),
                "needs a name",
            ),
            (
                "swatch_palette_delete",
                json!({"name": "nope"}),
                "no palette",
            ),
            (
                "swatch_palette_add_colours",
                json!({"colors": ["#zzzzzz"]}),
                "not a colour",
            ),
        ] {
            let err = call(&mut ui, cmd, args.clone()).expect_err(&format!("{cmd} {args}"));
            assert!(err.contains(want), "{cmd} {args}: {err}");
        }
        // A long name is cut, a full palette takes no more colours.
        let long = "x".repeat(5000);
        let made = call(&mut ui, "swatch_palette_create", json!({"name": long})).expect("long");
        assert_eq!(made["name"].as_str().map(|n| n.chars().count()), Some(60));
        let many: Vec<String> = (0..300).map(|i| format!("#{:06x}", i)).collect();
        let r = call(
            &mut ui,
            "swatch_palette_add_colours",
            json!({"name": made["name"], "colors": many}),
        )
        .expect("many");
        assert_eq!(r["colours"], crate::swatches::MAX_SWATCHES);
        assert_eq!(ui.swatches.palettes().len(), 2);
    }
}
