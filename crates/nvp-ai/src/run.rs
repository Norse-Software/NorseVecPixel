//! Running a request: build, send, check the status, parse.

use crate::provider::{
    AiError, AiOutput, AiRequest, HttpRequest, HttpResponse, Provider, ProviderConfig,
};

/// Sends HTTP requests. The program supplies the real one; tests supply a fake.
pub trait Transport: Send + Sync {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, AiError>;

    /// Like `send`, for a header-less picture fetch that may follow redirects: every hop must be
    /// accepted by `allow`. A transport that never follows redirects just sends.
    fn send_following(
        &self,
        request: &HttpRequest,
        _allow: &dyn Fn(&str) -> bool,
    ) -> Result<HttpResponse, AiError> {
        self.send(request)
    }
}

/// `e` with `key` removed from every text it carries.
fn clean_error(e: AiError, key: Option<&str>) -> AiError {
    let Some(k) = key else { return e };
    match e {
        AiError::Network(s) => AiError::Network(redact(&s, k)),
        AiError::BadAnswer(s) => AiError::BadAnswer(redact(&s, k)),
        AiError::Limit(s) => AiError::Limit(redact(&s, k)),
        AiError::Invalid(s) => AiError::Invalid(redact(&s, k)),
        AiError::Unsupported(s) => AiError::Unsupported(redact(&s, k)),
        AiError::Provider { status, message } => AiError::Provider {
            status,
            message: redact(&message, k),
        },
        AiError::KeyRefused => AiError::KeyRefused,
    }
}

/// An answer with `key` removed from its words (a service may echo what it was sent).
fn clean_answer(a: Answer, key: Option<&str>) -> Answer {
    match (a, key) {
        (Answer::Text(t), Some(k)) => Answer::Text(redact(&t, k)),
        (a, _) => a,
    }
}

/// `text` with every occurrence of `key` replaced, so a key can never end up in a message.
pub fn redact(text: &str, key: &str) -> String {
    if key.len() < 4 {
        return text.to_string();
    }
    text.replace(key, "[key]")
}

/// What came back from a request.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Image(Vec<u8>),
    Text(String),
}

/// Asks `provider` and returns the picture's bytes (an error if the answer is words).
pub fn run(
    provider: &dyn Provider,
    config: &ProviderConfig,
    key: Option<&str>,
    request: &AiRequest,
    transport: &dyn Transport,
) -> Result<Vec<u8>, AiError> {
    match run_any(provider, config, key, request, transport)? {
        Answer::Image(bytes) => Ok(bytes),
        Answer::Text(t) => Err(AiError::BadAnswer(format!(
            "no picture came back, the service wrote: {}",
            t.chars().take(200).collect::<String>()
        ))),
    }
}

/// Asks `provider` and returns the words (an error if the answer is a picture).
pub fn run_text(
    provider: &dyn Provider,
    config: &ProviderConfig,
    key: Option<&str>,
    request: &AiRequest,
    transport: &dyn Transport,
) -> Result<String, AiError> {
    match run_any(provider, config, key, request, transport)? {
        Answer::Text(t) => Ok(t),
        Answer::Image(_) => Err(AiError::BadAnswer(
            "a picture came back instead of words".into(),
        )),
    }
}

/// The models a service says it has (empty when it cannot say).
pub fn list_models(
    provider: &dyn Provider,
    config: &ProviderConfig,
    key: Option<&str>,
    transport: &dyn Transport,
) -> Result<Vec<String>, AiError> {
    let Some(req) = provider.models_request(config, key) else {
        return Ok(Vec::new());
    };
    let answer = transport.send(&req).map_err(|e| clean_error(e, key))?;
    if !(200..=299).contains(&answer.status) {
        return Err(clean_error(
            match answer.status {
                401 | 403 => AiError::KeyRefused,
                status => AiError::Provider {
                    status,
                    message: provider
                        .error_message(&answer.body)
                        .unwrap_or_else(|| "no details".into()),
                },
            },
            key,
        ));
    }
    let mut names = provider.parse_models(&answer);
    names.sort();
    names.dedup();
    names.truncate(500);
    Ok(names)
}

/// Asks `provider`: checks the action and the key, sends, checks the status, reads the answer.
pub fn run_any(
    provider: &dyn Provider,
    config: &ProviderConfig,
    key: Option<&str>,
    request: &AiRequest,
    transport: &dyn Transport,
) -> Result<Answer, AiError> {
    let info = provider.info();
    if !info.actions.contains(&request.action()) {
        return Err(AiError::Unsupported(format!(
            "{} cannot do \"{}\"",
            info.name,
            request.action().label()
        )));
    }
    if info.needs_key && key.is_none_or(|k| k.trim().is_empty()) {
        return Err(AiError::Invalid(format!(
            "no key is saved for {}",
            info.name
        )));
    }
    let clean = |e: AiError| clean_error(e, key);
    if let Some(done) = provider.run_flow(request, config, key, transport) {
        return done.map_err(clean);
    }
    let http = provider.build(request, config, key).map_err(clean)?;
    let answer = transport.send(&http).map_err(clean)?;
    match answer.status {
        200..=299 => {}
        401 | 403 => return Err(AiError::KeyRefused),
        429 => {
            let why = provider
                .error_message(&answer.body)
                .unwrap_or_else(|| "too many requests".into());
            return Err(clean(AiError::Limit(why)));
        }
        status => {
            let message = provider
                .error_message(&answer.body)
                .unwrap_or_else(|| "no details".into());
            return Err(clean(AiError::Provider { status, message }));
        }
    }
    match provider.parse(&answer).map_err(clean)? {
        AiOutput::Image(bytes) => Ok(Answer::Image(bytes)),
        AiOutput::Text(text) => Ok(clean_answer(Answer::Text(text), key)),
        AiOutput::ImageUrl(url) => {
            let get = HttpRequest {
                method: crate::provider::Method::Get,
                url,
                headers: Vec::new(),
                body: crate::provider::Body::None,
            };
            let allow = |u: &str| provider.redirect_allowed(u);
            let picture = transport.send_following(&get, &allow).map_err(clean)?;
            if !(200..=299).contains(&picture.status) {
                return Err(AiError::Provider {
                    status: picture.status,
                    message: "the picture could not be fetched".into(),
                });
            }
            Ok(Answer::Image(picture.body))
        }
    }
}

#[cfg(test)]
mod redact_tests {
    use super::fake::Fake;
    use super::*;
    use crate::provider::ProviderConfig;

    const KEY: &str = "sk-very-secret-key";

    fn config() -> ProviderConfig {
        ProviderConfig {
            endpoint: "https://api.example.com/v1".into(),
            model: "m".into(),
            ..Default::default()
        }
    }

    fn picture() -> AiRequest {
        AiRequest::TextToImage {
            prompt: "a fox".into(),
            width: 512,
            height: 512,
        }
    }

    fn echo(status: u16) -> Result<HttpResponse, AiError> {
        Ok(HttpResponse {
            status,
            body: format!(r#"{{"error":{{"message":"bad key {KEY}"}}}}"#).into_bytes(),
        })
    }

    #[test]
    fn a_limit_answer_that_echoes_the_key_is_redacted() {
        let fake = Fake::new(vec![echo(429)]);
        let e = run(
            &crate::openai::OpenAiCompatible,
            &config(),
            Some(KEY),
            &picture(),
            &fake,
        )
        .unwrap_err();
        assert!(matches!(e, AiError::Limit(_)), "{e:?}");
        assert!(!e.to_string().contains(KEY), "{e}");
    }

    #[test]
    fn errors_of_the_model_list_and_of_transports_are_redacted() {
        let p = crate::openai::OpenAiCompatible;
        let fake = Fake::new(vec![echo(500)]);
        if p.models_request(&config(), Some(KEY)).is_some() {
            let e = list_models(&p, &config(), Some(KEY), &fake).unwrap_err();
            assert!(!e.to_string().contains(KEY), "{e}");
        }
        for e in [
            AiError::Invalid(format!("x {KEY}")),
            AiError::Limit(format!("x {KEY}")),
            AiError::Unsupported(format!("x {KEY}")),
            AiError::Network(format!("x {KEY}")),
        ] {
            let c = clean_error(e, Some(KEY));
            assert!(!c.to_string().contains(KEY), "{c}");
        }
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Mutex;

    /// Answers with the given responses in order and remembers what was sent.
    pub struct Fake {
        pub answers: Mutex<Vec<Result<HttpResponse, AiError>>>,
        pub sent: Mutex<Vec<HttpRequest>>,
    }

    impl Fake {
        pub fn new(answers: Vec<Result<HttpResponse, AiError>>) -> Self {
            Self {
                answers: Mutex::new(answers),
                sent: Mutex::new(Vec::new()),
            }
        }
    }

    impl Transport for Fake {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, AiError> {
            self.sent.lock().unwrap().push(request.clone());
            let mut a = self.answers.lock().unwrap();
            if a.is_empty() {
                return Err(AiError::Network("nothing left to answer".into()));
            }
            a.remove(0)
        }
    }
}
