//! The Model Context Protocol, the small part agents need: `initialize`, `ping`, `tools/list`,
//! `tools/call` and empty resource and prompt lists. Messages are JSON-RPC 2.0, one per line.
//!
//! This crate knows nothing about pictures or documents. The program gives it a `Backend` (the
//! tools and what they do); `serve` lets agents connect over a local Unix socket, `bridge`
//! is what `norsevecpixel --mcp-stdio` runs (it passes the lines between an agent's standard
//! input and output and the socket of a RUNNING program), and `serve_stream` answers on a pair
//! of streams directly (what the headless `norsevecpixel --mcp` does with its stdin/stdout).

mod base64;
mod bridge;
mod message;
mod server;
mod stream;

pub use bridge::{bridge, find_socket, socket_dir};
pub use message::handle_message;
pub use server::{Server, serve};
pub use stream::serve_stream;

use serde_json::Value;

/// What a tool is and how to call it.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    /// Letters, digits, `_` and `-` (some clients accept nothing else).
    pub name: String,
    pub description: String,
    /// A JSON schema of an object, kept to the part every client understands: `type`,
    /// `description`, `enum`, `items`, `properties`, `required`, `minimum`, `maximum`.
    pub input_schema: Value,
    /// The tool only looks (it changes nothing).
    pub read_only: bool,
    /// The tool can lose work or write files.
    pub destructive: bool,
}

/// One piece of an answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    /// A picture: PNG bytes.
    Image(Vec<u8>),
}

/// The answer to a tool call.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub content: Vec<Content>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(s: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text(s.into())],
            is_error: false,
        }
    }

    pub fn error(s: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text(s.into())],
            is_error: true,
        }
    }
}

/// The program's side: what tools there are and what they do. Called from the server's
/// threads, so it must be shareable; `call` may wait for the program to answer.
pub trait Backend: Send + Sync {
    fn tools(&self) -> Vec<ToolSpec>;
    fn call(&self, name: &str, arguments: Value) -> ToolResult;
    /// Text that tells an agent what this server is and how to use it well.
    fn instructions(&self) -> String;
    /// A name and version for the handshake.
    fn server_name(&self) -> String;
    /// A client has gone away (so unfinished work of its own can be dropped).
    fn client_gone(&self) {}
}
