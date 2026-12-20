//! Plugin host. A plugin is a folder with `manifest.json` and a WebAssembly module. It runs in a
//! sandbox: no files, no network, no clock, no imports at all. The program hands it pixels and
//! numbers and takes pixels back; every call has a limit of work (fuel) and memory, so a plugin
//! that loops forever or asks for too much is stopped.
//!
//! The plugin interface (version 2, which still loads version 1 plugins; see `docs/PLUGINS.md`).
//! Version 2 adds, for menu commands only, `reads` (pixels, the selection, layer contents given
//! with the input) and `calls` in the answer: registry commands the program runs under the
//! permissions the user granted. Version 1:
//! exports `memory`, `nvp_abi_version() -> i32` (1), `nvp_alloc(len: i32) -> i32` (0 = no room),
//! and for pixel filters `nvp_filter(index, ptr, width, height, params_ptr, param_count) -> i32`
//! which changes `width * height` RGBA8 pixels (sRGB, straight alpha) at `ptr` in place and
//! returns 0 when it worked. Menu commands: `nvp_command(index, in_ptr, in_len) -> i64` reads a JSON
//! summary of the document and returns the address and length of a JSON list of operations
//! (`(len << 32) | ptr`, 0 = nothing to do); see `command.rs`.

pub mod ai;
pub mod command;
pub mod host;
pub mod manifest;

pub use ai::{BuildInput, BuildOutput, ParseInput, ParseOutput, PartOut, host_allowed, host_of};
pub use command::{
    Call, DocSummary, LayerInfo, MAX_CALLS, NewKind, Op, Reply, Target, command_input,
    command_input_with, parse_reply,
};
pub use host::{ImportedImage, Limits, Plugin, PluginError, PluginHost, Status, load_folder};
pub use manifest::{
    AI_ACTIONS, AiProviderDecl, CommandDecl, FilterDecl, FormatDecl, MAX_PARAMS, Manifest,
    PERMISSIONS, ParamDecl, ParamKind, READS,
};
