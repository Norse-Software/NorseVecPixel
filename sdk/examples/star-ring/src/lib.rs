//! Example command plugin of interface version 2: a ring of stars made with the program's own
//! `shape_add` command (so every star is an editable shape) inside a new group, all one undo
//! step. The manifest asks for the "edit" permission, which the user must tick in Plugins.
use nvp_plugin_sdk::{CommandInput, Op, Plugin, Reply, export_plugin};
use serde_json::json;

#[derive(Default)]
pub struct StarRing;

/// The command, apart from the plumbing.
pub fn ring(input: &CommandInput) -> Reply {
    let count = input.param("count", 12.0).clamp(3.0, 60.0) as u32;
    let size = input.param("size", 40.0).clamp(4.0, 400.0);
    let d = &input.document;
    // Round the selection's box, else round the middle of the page.
    let (cx, cy, r) = match d.selection {
        Some([x, y, w, h]) if w > 0 && h > 0 => (
            f64::from(x) + f64::from(w) / 2.0,
            f64::from(y) + f64::from(h) / 2.0,
            f64::from(w.min(h)) / 2.0,
        ),
        _ => (
            f64::from(d.width) / 2.0,
            f64::from(d.height) / 2.0,
            f64::from(d.width.min(d.height)) / 3.0,
        ),
    };
    if r < size / 2.0 {
        return Reply::error("the ring is too small for stars of that size");
    }
    let mut reply = Reply::new().op(Op::AddLayer {
        name: "Star ring".into(),
        group: true,
        parent: None,
        as_name: Some("ring".into()),
    });
    for i in 0..count {
        let a = std::f64::consts::TAU * f64::from(i) / f64::from(count);
        let (x, y) = (cx + r * a.cos() - size / 2.0, cy + r * a.sin() - size / 2.0);
        // A hue that walks round the ring.
        let t = f64::from(i) / f64::from(count);
        let c = |k: f64| (127.5 + 127.5 * (std::f64::consts::TAU * (t + k)).cos()).round() as u8;
        reply = reply.call(
            "shape_add",
            json!({
                "kind": "star", "name": format!("Star {}", i + 1), "parent": "Star ring",
                "rect": [x, y, size, size],
                "fill": format!("#{:02x}{:02x}{:02x}", c(0.0), c(1.0 / 3.0), c(2.0 / 3.0)),
            }),
        );
    }
    reply.message(&format!("Made {count} stars"))
}

impl Plugin for StarRing {
    fn command(&mut self, _index: usize, input: &CommandInput) -> Reply {
        ring(input)
    }
}

export_plugin!(StarRing);

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_plugin_sdk::abi;

    const INPUT: &str = r#"{"abi":2,"command":"ring","params":{"count":6,"size":20},
      "document":{"name":"D","width":400,"height":300,"dpi":72,"selected":[],"selection":null,
      "layers":[]},"contents":[]}"#;

    #[test]
    fn the_ring_is_one_group_and_a_shape_call_per_star() {
        let input: CommandInput = serde_json::from_str(INPUT).unwrap();
        assert_eq!(input.abi, 2);
        let v: serde_json::Value = serde_json::from_str(&ring(&input).to_json()).unwrap();
        assert_eq!(v["message"], "Made 6 stars");
        assert_eq!(v["ops"][0]["op"], "add_layer");
        let calls = v["calls"].as_array().unwrap();
        assert_eq!(calls.len(), 6);
        assert_eq!(calls[0]["name"], "shape_add");
        assert_eq!(calls[0]["args"]["kind"], "star");
        // The first star sits right of the middle, a radius away.
        assert_eq!(calls[0]["args"]["rect"][0], 200.0 + 100.0 - 10.0);
        assert!(calls[0]["args"]["fill"].as_str().unwrap().starts_with('#'));
    }

    #[test]
    fn version_2_inputs_read_pixels_and_the_selection() {
        let text = r#"{"abi":2,"command":"ring","params":{},
          "document":{"name":"D","width":4,"height":4,"dpi":72,"selected":[1],"selection":[0,0,2,1],"layers":[]},
          "pixels":{"layer":1,"x":0,"y":0,"width":2,"height":1,"aligned":true,"rgba":"AQIDBAUGBwg="},
          "selection":{"x":0,"y":0,"width":2,"height":1,"mask":"//8="}}"#;
        let input: CommandInput = serde_json::from_str(text).unwrap();
        assert_eq!(
            input.pixels.as_ref().unwrap().bytes().unwrap(),
            vec![1, 2, 3, 4, 5, 6, 7, 8]
        );
        assert_eq!(
            input.selection.as_ref().unwrap().bytes().unwrap(),
            vec![255, 255]
        );
        // A version 1 input (no reads) still reads.
        let v1 = r#"{"abi":1,"command":"x","document":{"name":"D","width":1,"height":1,"dpi":72,"selected":[],"selection":null,"layers":[]}}"#;
        assert!(
            serde_json::from_str::<CommandInput>(v1)
                .unwrap()
                .pixels
                .is_none()
        );
    }

    #[test]
    fn the_exported_command_answers_through_memory_and_speaks_version_2() {
        assert_eq!(abi::ABI_VERSION, 2);
        let mut p = StarRing;
        let bytes = INPUT.as_bytes();
        let (ptr, len) =
            abi::call_command(&mut p, 0, bytes.as_ptr() as usize, bytes.len()).unwrap();
        let out = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        let v: serde_json::Value = serde_json::from_slice(out).unwrap();
        assert_eq!(v["calls"].as_array().unwrap().len(), 6);
    }
}
