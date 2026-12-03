//! MCP over a plain pair of streams (standard input and output of a headless program): one
//! JSON-RPC message per line in, one answer per line out. No token: whoever holds the streams
//! (the process that started the program) is trusted, as with every stdio MCP server.

use std::io::{BufRead, Write};

use crate::server::read_line_limited;
use crate::{Backend, handle_message};

/// Answers the messages read from `input` on `output` until `input` ends (or a line is longer
/// than the limit, or `output` breaks), then tells the backend the client is gone. Calls are
/// handled one after the other, in the order they arrive.
pub fn serve_stream<R: BufRead, W: Write>(backend: &dyn Backend, mut input: R, mut output: W) {
    let mut line = String::new();
    while read_line_limited(&mut input, &mut line).is_some() {
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(answer) = handle_message(backend, text)
            && (output.write_all(answer.as_bytes()).is_err()
                || output.write_all(b"\n").is_err()
                || output.flush().is_err())
        {
            break;
        }
    }
    backend.client_gone();
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::atomic::{AtomicBool, Ordering};

    use serde_json::Value;

    use super::*;
    use crate::message::tests::Fake;
    use crate::{ToolResult, ToolSpec};

    /// The fake backend, remembering that its client went away.
    struct Watched {
        gone: AtomicBool,
    }

    impl Backend for Watched {
        fn tools(&self) -> Vec<ToolSpec> {
            Fake.tools()
        }
        fn call(&self, name: &str, arguments: Value) -> ToolResult {
            Fake.call(name, arguments)
        }
        fn instructions(&self) -> String {
            Fake.instructions()
        }
        fn server_name(&self) -> String {
            Fake.server_name()
        }
        fn client_gone(&self) {
            self.gone.store(true, Ordering::Relaxed);
        }
    }

    #[test]
    fn lines_in_answers_out_and_the_end_of_input_is_noticed() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"echo","arguments":{"text":"hi"}}}"#,
            "\n",
            "not json\n",
        );
        let backend = Watched {
            gone: AtomicBool::new(false),
        };
        let mut out = Vec::new();
        serve_stream(&backend, Cursor::new(input.as_bytes()), &mut out);
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            lines.len(),
            3,
            "blank lines and notifications get nothing: {text}"
        );
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "fake");
        assert_eq!(lines[1]["result"]["content"][0]["text"], "hi");
        assert_eq!(lines[2]["error"]["code"], -32700);
        assert!(backend.gone.load(Ordering::Relaxed));
    }

    #[test]
    fn a_broken_output_ends_the_loop() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("closed"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let backend = Watched {
            gone: AtomicBool::new(false),
        };
        let input = concat!(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#, "\n");
        serve_stream(&backend, Cursor::new(input.as_bytes()), Broken);
        assert!(backend.gone.load(Ordering::Relaxed));
    }
}
