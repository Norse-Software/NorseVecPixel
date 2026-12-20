//! The work of a frame that does not need a window: preferences that act continuously, the
//! autosave timer, agents' calls, and the answers of AI services and plugins that run on
//! threads. The windowed program calls `Ui::service_tick` once per frame; the headless host
//! (`headless.rs`) calls the same function from its own loop, so both run the same code.

use std::time::Duration;

use crate::app::Ui;

impl Ui {
    /// One frame's worth of window-free work. Returns true while something is going on in the
    /// background (an AI request, a plugin, an agent's job), so the caller looks again soon.
    pub fn service_tick(&mut self, ctx: &egui::Context) -> bool {
        self.apply_preferences(ctx);
        self.ensure_sharp_painter();
        self.sync_tool_brush();
        self.note_saved_state();
        self.publish_picker_extras(ctx);
        self.settle_live_edits(ctx);
        // The Effects timeline: playback, and keys for edits of animated properties.
        self.anim_tick(ctx);
        self.anim_settle_edits();
        // Bones and puppets of a still document follow edits of their bones.
        self.rig_tick();
        self.anim_poll_export(ctx);
        self.audio_follow();
        self.render_queue_tick(ctx);
        self.autosave_tick(ctx);
        // Results of jobs first, so a command that asks about them sees them.
        let ai = self.ai_poll();
        let plugin = self.poll_plugin() | self.poll_plugin_command() | self.poll_open();
        let placing = self.poll_placing();
        let merging = self.poll_merge();
        let sharing = self.meme_anim_poll();
        self.api_poll(ctx);
        // The text being edited, drawn in the background while a control is dragged: looked
        // for again soon, so the canvas follows closely.
        if self.poll_text_redraw() {
            ctx.request_repaint_after(Duration::from_millis(4));
        }
        // Files being placed: looked at again soon, so they go in one after the other quickly.
        if placing {
            ctx.request_repaint_after(Duration::from_millis(15));
        }
        let busy = ai || plugin || placing || merging || sharing || self.api_jobs_running() > 0;
        if busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        busy
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// A network that answers every request with a fixed picture (no real service).
    struct Picture(Vec<u8>);

    impl nvp_ai::Transport for Picture {
        fn send(&self, _r: &nvp_ai::HttpRequest) -> Result<nvp_ai::HttpResponse, nvp_ai::AiError> {
            let body =
                serde_json::json!({"data": [{"b64_json": nvp_core::base64::encode(&self.0)}]});
            Ok(nvp_ai::HttpResponse {
                status: 200,
                body: body.to_string().into_bytes(),
            })
        }
    }

    fn png() -> Vec<u8> {
        let img = nvp_io::Rgba8Image {
            width: 8,
            height: 8,
            data: vec![200; 8 * 8 * 4],
            source_profile: None,
        };
        nvp_io::encode_png(&img).unwrap()
    }

    #[test]
    fn an_ai_answer_arrives_through_the_tick_without_any_window() {
        let mut ui = Ui::new();
        let keys = Arc::new(nvp_ai::MemoryKeys::default());
        nvp_ai::KeyStore::set(&*keys, "openai", "test-key").unwrap();
        ui.ai_services = crate::aiui::Services {
            keys,
            net: Arc::new(Picture(png())),
        };
        ui.settings.ai_provider = "openai".into();
        ui.settings.agents_enabled = true;
        ui.settings.agents_groups = crate::api::ALL_GROUPS;
        ui.api.headless = true;
        ui.api.ai_auto_send = true;
        let _ = ui.fonts.set(nvp_text::FontLibrary::empty());
        let before = ui.doc.walk().len();
        let out = ui
            .api_dispatch("ai_generate_image", serde_json::json!({"prompt": "a dot"}))
            .unwrap();
        assert_eq!(out.value["state"], "working", "{}", out.value);
        let ctx = egui::Context::default();
        let started = std::time::Instant::now();
        while ui.ai.api_state().0 != "idle" {
            ctx.begin_pass(egui::RawInput::default());
            ui.service_tick(&ctx);
            ctx.end_pass().textures_delta.clear();
            std::thread::sleep(Duration::from_millis(5));
            assert!(started.elapsed().as_secs() < 20, "the answer never came");
        }
        assert_eq!(ui.doc.walk().len(), before + 1, "{:?}", ui.message);
    }

    #[test]
    fn without_the_operator_flag_an_ai_request_waits_for_a_person() {
        let mut ui = Ui::new();
        ui.ai_services = crate::aiui::Services {
            keys: Arc::new(nvp_ai::MemoryKeys::default()),
            net: Arc::new(Picture(png())),
        };
        ui.settings.ai_provider = "openai".into();
        ui.settings.agents_enabled = true;
        ui.settings.agents_groups = crate::api::ALL_GROUPS;
        let out = ui
            .api_dispatch("ai_generate_image", serde_json::json!({"prompt": "a dot"}))
            .unwrap();
        assert_eq!(out.value["state"], "confirming");
    }
}
