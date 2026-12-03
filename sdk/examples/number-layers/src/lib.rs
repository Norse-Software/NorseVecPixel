//! Example command plugin: numbers the layers.
use nvp_plugin_sdk::{CommandInput, Op, Plugin, Reply, export_plugin};

#[derive(Default)]
pub struct NumberLayers;

/// The command, apart from the plumbing.
pub fn number(input: &CommandInput) -> Reply {
    let digits = input.param("digits", 2.0).clamp(1.0, 4.0) as usize;
    let mut reply = Reply::new();
    let mut n = 0;
    for layer in &input.document.layers {
        // Adjustment and filter layers have no picture of their own; leave locked ones alone.
        if layer.locked {
            continue;
        }
        n += 1;
        let base = layer
            .name
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ');
        reply = reply.op(Op::Rename {
            layer: layer.id.into(),
            name: format!("{n:0digits$} {base}"),
        });
    }
    if n == 0 {
        return Reply::error("there are no layers to number");
    }
    reply.message(&format!("Numbered {n} layers"))
}

impl Plugin for NumberLayers {
    fn command(&mut self, _index: usize, input: &CommandInput) -> Reply {
        number(input)
    }
}

export_plugin!(NumberLayers);

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_plugin_sdk::abi;

    const INPUT: &str = r#"{"abi":1,"command":"number","params":{"digits":3},
      "document":{"name":"D","width":10,"height":10,"dpi":72,"selected":[],"selection":null,
      "layers":[
        {"id":4,"name":"Sky","kind":"pixel","visible":true,"locked":false,"opacity":1.0,"blend":"Normal","parent":null,"bounds":null},
        {"id":5,"name":"07 Sun","kind":"pixel","visible":true,"locked":true,"opacity":1.0,"blend":"Normal","parent":null,"bounds":null},
        {"id":9,"name":"05 Tree","kind":"pixel","visible":true,"locked":false,"opacity":1.0,"blend":"Normal","parent":null,"bounds":null}]}}"#;

    #[test]
    fn layers_get_numbers_and_locked_ones_are_skipped() {
        let input: CommandInput = serde_json::from_str(INPUT).unwrap();
        let v: serde_json::Value = serde_json::from_str(&number(&input).to_json()).unwrap();
        assert_eq!(v["message"], "Numbered 2 layers");
        let ops = v["ops"].as_array().unwrap();
        assert_eq!(ops.len(), 2);
        assert_eq!(ops[0]["op"], "rename");
        assert_eq!(ops[0]["layer"], 4);
        assert_eq!(ops[0]["name"], "001 Sky");
        assert_eq!(ops[1]["name"], "002 Tree");
    }

    #[test]
    fn the_exported_command_answers_through_memory() {
        let mut p = NumberLayers;
        let bytes = INPUT.as_bytes();
        let (ptr, len) =
            abi::call_command(&mut p, 0, bytes.as_ptr() as usize, bytes.len()).unwrap();
        let out = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        let v: serde_json::Value = serde_json::from_slice(out).unwrap();
        assert_eq!(v["ops"].as_array().unwrap().len(), 2);
        // Damaged input gives an error answer, not a crash.
        let (ptr, len) = abi::call_command(&mut p, 0, b"{".as_ptr() as usize, 1).unwrap();
        let out = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        assert!(String::from_utf8_lossy(out).contains("error"));
    }
}
