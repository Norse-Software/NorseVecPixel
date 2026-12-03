//! BYOK AI plugin. The user supplies their own API key; no keys and no service come from us.
//!
//! Principles:
//! - Nothing leaves the machine until the user triggers an AI action and confirms it.
//! - Keys live in the OS keyring (Secret Service), never in document files or logs.
//! - A provider is a pair of pure functions: it BUILDS an HTTP request and PARSES the answer. The
//!   transport (the part that really talks to the network) and the key store are separate
//!   objects the program supplies, so everything here is testable without a network.

pub mod anthropic;
pub mod comfyui;
pub mod gemini;
pub mod keys;
pub mod net;
pub mod ollama;
pub mod openai;
pub mod provider;
pub mod run;
pub mod stability;

pub use keys::{KeyStore, KeyringKeys, MemoryKeys, system_keys};
pub use net::Network;
pub use provider::{
    Action, AiError, AiOutput, AiRequest, Body, EditKind, EditRequest, HttpRequest, HttpResponse,
    Method, Part, Provider, ProviderConfig, ProviderInfo,
};
pub use run::{Answer, Transport, list_models, redact, run, run_any, run_text};

/// Providers added while the program runs (by plugins). Replaced as a whole on every reload.
static EXTRA: std::sync::RwLock<Vec<std::sync::Arc<dyn Provider>>> =
    std::sync::RwLock::new(Vec::new());

/// Replaces the extra providers (those of plugins). Built-in ids cannot be taken over.
pub fn set_extra_providers(list: Vec<std::sync::Arc<dyn Provider>>) {
    let built_in: Vec<&'static str> = built_in().iter().map(|p| p.info().id).collect();
    let list: Vec<_> = list
        .into_iter()
        .filter(|p| !built_in.contains(&p.info().id))
        .collect();
    if let Ok(mut w) = EXTRA.write() {
        *w = list;
    }
}

/// A provider shared with the registry.
struct Shared(std::sync::Arc<dyn Provider>);

impl Provider for Shared {
    fn info(&self) -> &ProviderInfo {
        self.0.info()
    }
    fn build(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        key: Option<&str>,
    ) -> Result<HttpRequest, AiError> {
        self.0.build(request, config, key)
    }
    fn parse(&self, response: &HttpResponse) -> Result<AiOutput, AiError> {
        self.0.parse(response)
    }
    fn models_request(&self, config: &ProviderConfig, key: Option<&str>) -> Option<HttpRequest> {
        self.0.models_request(config, key)
    }
    fn parse_models(&self, response: &HttpResponse) -> Vec<String> {
        self.0.parse_models(response)
    }
    fn run_flow(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        key: Option<&str>,
        transport: &dyn run::Transport,
    ) -> Option<Result<run::Answer, AiError>> {
        self.0.run_flow(request, config, key, transport)
    }
    fn error_message(&self, body: &[u8]) -> Option<String> {
        self.0.error_message(body)
    }
}

fn built_in() -> Vec<Box<dyn Provider>> {
    vec![
        Box::new(openai::OpenAiCompatible),
        Box::new(stability::Stability),
        Box::new(gemini::Gemini),
        Box::new(anthropic::Anthropic),
        Box::new(ollama::Ollama),
        Box::new(comfyui::ComfyUi::default()),
    ]
}

/// Every provider the program knows, in the order the UI lists them (plugins last).
pub fn providers() -> Vec<Box<dyn Provider>> {
    let mut all = built_in();
    if let Ok(extra) = EXTRA.read() {
        all.extend(
            extra
                .iter()
                .map(|p| Box::new(Shared(p.clone())) as Box<dyn Provider>),
        );
    }
    all
}

/// The provider with this id.
pub fn provider(id: &str) -> Option<Box<dyn Provider>> {
    providers().into_iter().find(|p| p.info().id == id)
}
