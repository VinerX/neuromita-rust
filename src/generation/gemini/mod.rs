mod options;
mod template;
use crate::generation::structured::ResponseMode;
pub use options::{GeminiRequestOptions, GeminiThinking, SystemInstructionMode, ThinkingLevel};
mod wire;

pub use template::{GeminiTemplate, GenerationSettings, PresetError};

use std::time::SystemTime;

use super::provider::GenerationInput;
use super::{
    GenerationError, GenerationObserver, GenerationProvider, PreparedRequest, ProviderFuture,
    ProviderKind, ProviderTemplate,
};

pub struct GeminiProvider {
    client: reqwest::Client,
}

impl GeminiProvider {
    pub fn new() -> Result<Self, GenerationError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| GenerationError::Transport(error.without_url().to_string()))?;
        Ok(Self { client })
    }

    async fn execute(
        &self,
        context: GenerationInput,
        template: GeminiTemplate,
        observer: &mut dyn GenerationObserver,
    ) -> Result<super::StructuredResponse, GenerationError> {
        let mode = context.response_mode();
        let encoded = wire::encode_observed(&context, &template)?;
        self.send_encoded(
            encoded,
            template,
            super::memory_refs::ResponseScope {
                mode,
                records: &context.context.memories,
            },
            None,
            context.retries,
            observer,
        )
        .await
    }

    async fn send_encoded(
        &self,
        encoded: wire::EncodedRequest,
        template: GeminiTemplate,
        scope: super::memory_refs::ResponseScope<'_>,
        permission: Option<super::VirtualPrompt<'_>>,
        policy: crate::settings::DialogueRetries,
        observer: &mut dyn GenerationObserver,
    ) -> Result<super::StructuredResponse, GenerationError> {
        let payload_json = serde_json::to_string(&encoded.body).map_err(|error| {
            GenerationError::Response(format!("cannot encode provider request: {error}"))
        })?;
        let mut endpoint = template.request_url();
        endpoint.set_query(None);
        endpoint.set_fragment(None);
        observer.request_prepared(PreparedRequest {
            protocol: "google_gemini_default".into(),
            dialect: "gemini_generate_content".into(),
            provider: ProviderKind::Gemini,
            model: template.model().into(),
            endpoint: endpoint.as_str().into(),
            temperature: encoded.body.generation_config["temperature"]
                .as_f64()
                .map(|v| v as f32),
            max_output_tokens: encoded.body.generation_config["maxOutputTokens"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok()),
            prompt: encoded.prompt.into(),
            payload_json: if encoded.media_present {
                "[REDACTED MULTIMODAL ATTACHMENTS]".into()
            } else {
                payload_json.as_str().into()
            },
            captured_at: SystemTime::now(),
        });
        match tokio::time::timeout(template.settings().timeout(), async {
            let result = if permission.is_none()
                && scope.mode != ResponseMode::GameMasterObservation
                && template.options().stream
                && template
                    .options()
                    .parameters
                    .as_ref()
                    .is_none_or(|p| p.streaming())
            {
                let mut parser = wire::StreamParser::default();
                let streamed = super::http::send_sse(
                    self.client
                        .post(template.stream_url())
                        .timeout(template.settings().timeout())
                        .header(reqwest::header::CONTENT_TYPE, "application/json")
                        .body(payload_json),
                    super::http::RetryPlan::new(template.options().max_retries, policy),
                    observer,
                    |event| parser.event(event),
                    false,
                )
                .await?;
                if streamed.finish_reason.as_deref() != Some("STOP") {
                    Err(GenerationError::Response(
                        "Gemini stream did not complete".into(),
                    ))
                } else if let Some(call) = streamed.native_call {
                    wire::native_structured(call)
                } else {
                    super::StructuredResponse::parse_for(&streamed.text, scope)
                }
            } else {
                let bytes = super::http::send_json(
                    permission,
                    self.client
                        .post(template.request_url())
                        .timeout(template.settings().timeout())
                        .header(reqwest::header::CONTENT_TYPE, "application/json")
                        .body(payload_json),
                    super::http::RetryPlan::new(template.options().max_retries, policy),
                    observer,
                    wire::observation_metadata,
                )
                .await?;
                wire::decode(&bytes, scope)
            };
            match result {
                Ok(response) => Ok(response),
                Err(GenerationError::EmptySpoken) => Err(GenerationError::EmptySpoken),
                Err(error) => {
                    observer.failed(&error);
                    Err(error)
                }
            }
        })
        .await
        {
            Ok(result) => result,
            Err(_) => {
                let error = GenerationError::DeadlineExceeded;
                observer.failed(&error);
                Err(error)
            }
        }
    }
}

impl GenerationProvider for GeminiProvider {
    fn generate_virtual<'a>(
        &'a self,
        prompt: super::VirtualPrompt<'a>,
        template: ProviderTemplate,
        observer: &'a mut dyn GenerationObserver,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            prompt.authorize()?;
            let ProviderTemplate::Gemini(template) = template else {
                return Err(GenerationError::Unavailable(template.kind()));
            };
            super::VirtualPrompt::check_parameters(
                "gemini",
                template.model(),
                template.options().parameters.as_ref(),
            )?;
            let mut encoded = wire::encode_virtual(prompt.messages(), &template)?;
            if let Some(frame) = prompt.frame {
                encoded.attach_frame(frame)?;
            }
            self.send_encoded(
                encoded,
                template,
                ResponseMode::Speech.into(),
                Some(prompt),
                Default::default(),
                observer,
            )
            .await
        })
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }

    fn generate(&self, context: GenerationInput, template: ProviderTemplate) -> ProviderFuture<'_> {
        Box::pin(async move {
            match template {
                ProviderTemplate::Gemini(template) => {
                    self.execute(context, template, &mut NoopObserver).await
                }
                other => Err(GenerationError::Unavailable(other.kind())),
            }
        })
    }

    fn generate_observed<'a>(
        &'a self,
        context: GenerationInput,
        template: ProviderTemplate,
        observer: &'a mut dyn GenerationObserver,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            match template {
                ProviderTemplate::Gemini(template) => {
                    self.execute(context, template, observer).await
                }
                other => Err(GenerationError::Unavailable(other.kind())),
            }
        })
    }
}

struct NoopObserver;
impl GenerationObserver for NoopObserver {}
