//! Publishing flow: data merge, document variables, document preflight and packaging.

use std::path::{Path, PathBuf};

use nvp_core::{DocInfo, SetInfo};
use nvp_pdf::Severity;
use serde_json::json;

use super::files::{check_path, pdf_colour_args};
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::datamergeui::{MergeExport, MergeFormat};

const RECORD: Param = Param::opt(
    "record",
    Ty::Int {
        min: 1,
        max: 100_000,
    },
    "Record number, counting from 1 (default 1).",
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "data_merge_load",
        group: Group::Files,
        summary: "Load a CSV, TSV or JSON file as the data source of a data merge.",
        help: "CSV and TSV follow RFC 4180 (quotes, doubled quotes, line breaks inside quotes); \
               the delimiter is found from the header line. JSON is an array of objects (the \
               keys are the columns), an array of arrays (the first is the header), or an \
               object holding exactly one such array. At most 100000 records and 256 columns; \
               a file over 64 MB is refused. Text containing {Column} takes the column's value; \
               a picture frame whose layer name is {Column} takes the picture file the column \
               names (a path, relative paths are read from the data file's folder; with agents \
               only inside the allowed folders).",
        params: &[Param::req(
            "path",
            Ty::Str,
            "Absolute path of the data file.",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: data_merge_load,
    },
    Spec {
        name: "data_merge_info",
        group: Group::Read,
        summary: "The loaded data source: columns, record count and the first records.",
        help: "",
        params: &[Param::opt(
            "first",
            Ty::Int {
                min: 1,
                max: 100_000,
            },
            "First record to list, counting from 1 (default 1); five are listed.",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: data_merge_info,
    },
    Spec {
        name: "data_merge_preview",
        group: Group::Files,
        summary: "Open the document with one record filled in as a new, unsaved tab.",
        help: "The open document is not changed. Placeholders with no matching column stay as \
               typed and are listed in `notes`.",
        params: &[RECORD],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: data_merge_preview,
    },
    Spec {
        name: "data_merge_export",
        group: Group::Files,
        summary: "Write one PDF or PNG per record, or one multi-page PDF of all records.",
        help: "`path` is a folder for one file per record (made when missing) or, with \
               single_pdf, the PDF file. File names come from `template`: {n} is the record \
               number (zero padded), {Column} a value; unsafe characters become _ and equal \
               names get -2, -3. The PDF settings are the person's (File > Export PDF); \
               pdf_colour, pdf_standard and pdf_impose here apply to this export only. \
               Runs on the UI thread: a thousand records take seconds.",
        params: &[
            Param::req(
                "path",
                Ty::Str,
                "Absolute path: a folder, or with single_pdf the PDF file.",
            ),
            Param::opt("format", Ty::Enum(&["pdf", "png"]), "Default pdf."),
            Param::opt(
                "single_pdf",
                Ty::Bool,
                "One multi-page PDF for all records (PDF only). Default false.",
            ),
            Param::opt(
                "first",
                Ty::Int {
                    min: 1,
                    max: 100_000,
                },
                "First record (default 1).",
            ),
            Param::opt(
                "last",
                Ty::Int {
                    min: 1,
                    max: 100_000,
                },
                "Last record (default: the last one).",
            ),
            Param::opt("template", Ty::Str, "File name template, default {n}."),
            Param::opt(
                "overwrite",
                Ty::Bool,
                "Replace files that exist. Default false.",
            ),
            Param::opt(
                "pdf_colour",
                Ty::Enum(&["rgb", "gray", "cmyk"]),
                "PDF colours (see file_export).",
            ),
            Param::opt(
                "pdf_standard",
                Ty::Enum(&["none", "x1a", "x4", "a2b"]),
                "PDF standard (see file_export).",
            ),
            Param::opt(
                "pdf_impose",
                Ty::Enum(&["none", "spreads", "two_up", "booklet"]),
                "Impose the pages of a single PDF (see file_export).",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: data_merge_export,
    },
    Spec {
        name: "doc_variable_set",
        group: Group::Edit,
        summary: "Set a document variable; {var:Name} in text shows its value.",
        help: "Names use letters, digits, spaces, _ and - (40 characters); values are one line \
               of at most 500 characters; at most 100 variables. Text that shows a variable \
               is drawn again when the value changes (the document redraws its fields).",
        params: &[
            Param::req("name", Ty::Str, "Variable name."),
            Param::req("value", Ty::Str, "Value."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: doc_variable_set,
    },
    Spec {
        name: "doc_variable_delete",
        group: Group::Edit,
        summary: "Delete a document variable.",
        help: "",
        params: &[Param::req("name", Ty::Str, "Variable name.")],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: doc_variable_delete,
    },
    Spec {
        name: "doc_variable_list",
        group: Group::Read,
        summary: "List the document variables.",
        help: "",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: doc_variable_list,
    },
    Spec {
        name: "doc_preflight",
        group: Group::Read,
        summary: "Check the document: missing fonts, low resolution, overset text, RGB in a CMYK job, bleed, empty frames, unknown fields.",
        help: "Every finding has a `kind` (missing_font, low_resolution, overset, rgb, no_bleed, \
               empty_frame, unknown_field, setup), a `severity` (error or warning), the \
               `layer` to select and the `page`. `setup` findings are those of pdf_preflight \
               for the colour and standard given. Fonts and overset text are only checked \
               once the fonts have loaded (`fonts_loaded`). With a data source loaded, \
               {Column} placeholders with no column are reported.",
        params: &[
            Param::opt(
                "pdf_colour",
                Ty::Enum(&["rgb", "gray", "cmyk"]),
                "The colours of the intended PDF.",
            ),
            Param::opt(
                "pdf_standard",
                Ty::Enum(&["none", "x1a", "x4", "a2b"]),
                "The intended PDF standard.",
            ),
            Param::opt(
                "pdf_bleed",
                Ty::Bool,
                "The intended PDF includes the bleed.",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: doc_preflight,
    },
    Spec {
        name: "package_create",
        group: Group::Files,
        summary: "Collect the document, its fonts and the data merge's files in a folder or zip, with a report.",
        help: "Fonts are copied only when their licence bits (OS/2 fsType) allow it: installable \
               (0) or editable (8) embedding; preview-and-print-only, restricted and unknown \
               fonts are listed in the report instead. The data file and the pictures it names \
               go to Links/. `path` is the folder that receives `<name> Package` (a folder) or \
               `<name> Package.zip`. Returns the report text.",
        params: &[
            Param::req(
                "path",
                Ty::Str,
                "Absolute path of the folder to make the package in.",
            ),
            Param::opt(
                "zip",
                Ty::Bool,
                "One zip file instead of a folder. Default false.",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: package_create,
    },
];

fn data_merge_load(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), true)?;
    let msg = ui.data_merge_load(&path).map_err(ApiError::new)?;
    let n = ui.merge.source.as_ref().map_or(0, |s| s.records.len());
    Ok(Out::json(json!({"ok": true, "message": msg, "records": n})))
}

fn data_merge_info(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let Some(src) = ui.merge.source.clone() else {
        return Err(ApiError::new("no data is loaded: data_merge_load first"));
    };
    let first = a.int("first").map_or(0, |v| v.max(1) as usize - 1);
    let rows: Vec<_> = src
        .records
        .iter()
        .enumerate()
        .skip(first)
        .take(5)
        .map(|(i, r)| {
            let mut m = serde_json::Map::new();
            for (c, v) in src.columns.iter().zip(r) {
                m.insert(c.clone(), json!(v));
            }
            json!({"record": i + 1, "values": m})
        })
        .collect();
    Ok(Out::json(json!({
        "name": src.name,
        "records": src.records.len(),
        "columns": src.columns,
        "listed": rows,
    })))
}

/// Pictures a record names may only be read inside the folders open to agents.
fn allow_in_dirs(ui: &Ui) -> impl Fn(&Path) -> Result<PathBuf, String> + use<> {
    let dirs = super::allowed_dirs_for(ui);
    move |p: &Path| {
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !["png", "jpg", "jpeg", "webp", "tif", "tiff", "bmp", "gif"].contains(&ext.as_str()) {
            return Err(format!("\"{}\" is not a picture file", p.display()));
        }
        if p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!("\"{}\" has .. in it", p.display()));
        }
        let real = p
            .canonicalize()
            .map_err(|e| format!("Cannot reach the picture \"{}\": {e}", p.display()))?;
        if dirs.iter().any(|d| real.starts_with(d)) {
            Ok(real)
        } else {
            Err(format!(
                "The picture \"{}\" is outside the folders open to agents",
                p.display()
            ))
        }
    }
}

fn data_merge_preview(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let rec = a.int("record").map_or(0, |v| v.max(1) as usize - 1);
    let allow = allow_in_dirs(ui);
    let (doc, notes) = ui.merged_document(rec, &allow).map_err(ApiError::new)?;
    ui.merge.record = rec;
    ui.open_merged_tab(doc);
    Ok(Out::json(
        json!({"ok": true, "record": rec + 1, "notes": notes}),
    ))
}

fn data_merge_export(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), false)?;
    let req = MergeExport {
        target: path,
        format: if a.text("format") == Some("png") {
            MergeFormat::Png
        } else {
            MergeFormat::Pdf
        },
        single_pdf: a.flag("single_pdf").unwrap_or(false),
        first: a.int("first").map_or(1, |v| v.max(1) as usize),
        last: a.int("last").map_or(0, |v| v.max(1) as usize),
        template: a.text("template").unwrap_or("{n}").to_string(),
        overwrite: a.flag("overwrite").unwrap_or(false),
    };
    let allow = allow_in_dirs(ui);
    // The person's PDF options stay as they were; the agent's apply to this export only.
    let keep = ui.pdf_options.clone();
    let mut o = keep.clone();
    let imposed = a.text("pdf_impose");
    if a.text("pdf_colour").is_some() || a.text("pdf_standard").is_some() || imposed.is_some() {
        pdf_colour_args(ui, a, &mut o)?;
    }
    ui.pdf_options = o;
    let r = ui.data_merge_export(&req, &allow);
    ui.pdf_options = keep;
    let r = r.map_err(ApiError::new)?;
    Ok(Out::json(json!({
        "ok": true,
        "records": r.records,
        "files": r.files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "notes": r.notes,
        "millis": r.millis as u64,
    })))
}

fn doc_variable_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = nvp_core::clean_var_name(a.text("name").unwrap_or(""));
    if name.is_empty() {
        return Err(ApiError::new(
            "the name is empty (use letters, digits, spaces, _ and -)",
        ));
    }
    let mut info: DocInfo = ui.doc.info().clone();
    if !info.vars.contains_key(&name) && info.vars.len() >= nvp_core::MAX_VARIABLES {
        return Err(ApiError::new(format!(
            "a document holds at most {} variables",
            nvp_core::MAX_VARIABLES
        )));
    }
    info.vars
        .insert(name.clone(), a.text("value").unwrap_or("").to_string());
    info.sanitize();
    ui.api_apply(Box::new(SetInfo::new(info)))?;
    Ok(Out::json(json!({"ok": true, "name": name})))
}

fn doc_variable_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = nvp_core::clean_var_name(a.text("name").unwrap_or(""));
    let mut info: DocInfo = ui.doc.info().clone();
    if info.vars.remove(&name).is_none() {
        return Err(ApiError::new(format!("there is no variable \"{name}\"")));
    }
    ui.api_apply(Box::new(SetInfo::new(info)))?;
    Ok(Out::ok("deleted"))
}

fn doc_variable_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let vars: Vec<_> = ui
        .doc
        .info()
        .vars
        .iter()
        .map(|(k, v)| json!({"name": k, "value": v}))
        .collect();
    Ok(Out::json(json!({"variables": vars})))
}

fn doc_preflight(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    ui.finish_pending_edits();
    let keep = ui.pdf_options.clone();
    let mut o = keep.clone();
    pdf_colour_args(ui, a, &mut o)?;
    if let Some(b) = a.flag("pdf_bleed") {
        o.bleed = b;
    }
    ui.pdf_options = o;
    let issues = ui.document_issues();
    ui.pdf_options = keep;
    let list: Vec<_> = issues
        .iter()
        .map(|i| {
            json!({
                "kind": i.kind.id(),
                "severity": if i.severity == Severity::Error { "error" } else { "warning" },
                "text": i.text,
                "layer": i.layer.map(|l| l.0),
                "page": i.page,
            })
        })
        .collect();
    let ok = !issues.iter().any(|i| i.severity == Severity::Error);
    Ok(Out::json(json!({
        "ok": ok,
        "fonts_loaded": ui.fonts.get().is_some(),
        "issues": list,
    })))
}

fn package_create(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let dir = check_path(ui, a.text("path").unwrap_or(""), false)?;
    let zip = a.flag("zip").unwrap_or(false);
    let (written, pkg) = ui.package_write(&dir, zip).map_err(ApiError::new)?;
    Ok(Out::json(json!({
        "ok": true,
        "written": written.display().to_string(),
        "fonts_copied": pkg.fonts_copied,
        "fonts_left_out": pkg.fonts_left_out,
        "files": pkg.entries.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
        "report": pkg.report,
    })))
}
