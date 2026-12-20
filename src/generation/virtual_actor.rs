//! Child of generation::provider. The provider entry accepts only a prepared
//! text prompt. No CharacterContext, Timeline view, tool loop or effect proposal.
use super::{
    AttemptObserver, GenerationError, GenerationPreset, NoopObserver, PromptMessage,
    ResponseGenerator, StructuredResponse, attempt_deadline,
};
use std::sync::Arc;

impl ResponseGenerator {
    pub(crate) async fn generate_virtual(
        &self,
        preset: GenerationPreset,
        messages: Vec<PromptMessage>,
    ) -> Result<StructuredResponse, GenerationError> {
        if messages.is_empty() {
            return Err(GenerationError::Response("empty virtual prompt".into()));
        }
        let prompt: Arc<[PromptMessage]> = messages.into();
        let mut attempts = preset.attempts();
        loop {
            let template = attempts.template().clone();
            let kind = template.kind();
            let deadline = attempt_deadline(&template)?;
            let mut sink = NoopObserver;
            let mut observer = AttemptObserver {
                inner: &mut sink,
                body_started: false,
            };
            let result = match self.providers.get(&kind) {
                Some(provider) => tokio::time::timeout_at(
                    deadline,
                    provider.generate_virtual(prompt.clone(), template, &mut observer),
                )
                .await
                .unwrap_or(Err(GenerationError::DeadlineExceeded)),
                None => Err(GenerationError::Unavailable(kind)),
            };
            match result {
                Ok(response) if response.tool_call.is_some() => {
                    return Err(GenerationError::Response(
                        "virtual actors cannot call tools".into(),
                    ));
                }
                Ok(response) => return Ok(response),
                Err(error) => {
                    if observer.body_started {
                        return Err(error);
                    }
                    let Some(delay) = attempts.advance(&error) else {
                        return Err(error);
                    };
                    if delay.is_zero() {
                        tokio::task::yield_now().await;
                    } else {
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        GenerationInput, GenerationObserver, GenerationProvider, PromptRole, ProviderFuture,
    };
    use super::*;
    use crate::generation::{
        ProviderKind, ProviderTemplate,
        openai::{OpenAiPresetDefinition, OpenAiProtocol, OpenAiTemplate},
    };

    struct Fixture;
    impl GenerationProvider for Fixture {
        fn kind(&self) -> ProviderKind {
            ProviderKind::OpenAi
        }
        fn generate(&self, _: GenerationInput, _: ProviderTemplate) -> ProviderFuture<'_> {
            panic!("ordinary actor generation must be unreachable")
        }
        fn generate_virtual<'a>(
            &'a self,
            prompt: Arc<[PromptMessage]>,
            template: ProviderTemplate,
            observer: &'a mut dyn GenerationObserver,
        ) -> ProviderFuture<'a> {
            Box::pin(async move {
                assert_eq!(prompt.len(), 1);
                if template.model() == "unavailable" {
                    if prompt[0].text.as_ref() == "partial" {
                        observer.stream_body_started();
                    }
                    return Err(GenerationError::Http(503));
                }
                match prompt[0].text.as_ref(){
                    "tool"=>Ok(serde_json::from_value(serde_json::json!({"segments":[{"text":"ignore"}],"tool_call":{"name":"reminder","args":{}}})).unwrap()),
                    "hello"=>Ok(StructuredResponse::spoken("reply")),
                    _=>std::future::pending().await,
                }
            })
        }
    }

    fn template(name: &str) -> ProviderTemplate {
        let protocol = OpenAiProtocol::Compatible;
        let definition = OpenAiPresetDefinition {
            protocol,
            endpoint: "https://fixture.invalid/".into(),
            model: name.into(),
            credential: None,
            temperature: 0.2,
            max_output_tokens: 128,
            timeout_ms: 100,
            options: protocol.options(),
            transforms: vec![],
        };
        ProviderTemplate::OpenAi(OpenAiTemplate::new(definition, None).unwrap())
    }

    fn preset() -> GenerationPreset {
        GenerationPreset::new(template("fixture"))
    }

    #[tokio::test]
    async fn virtual_dispatch_follows_preset_fallback_only_before_output() {
        use crate::generation::resilience::AttemptGroup;
        let provider: Arc<dyn GenerationProvider> = Arc::new(Fixture);
        let generator = ResponseGenerator::new([provider]).unwrap();
        let fallback = || {
            GenerationPreset::with_groups(vec![
                AttemptGroup::single(template("unavailable")),
                AttemptGroup::single(template("fixture")),
            ])
        };
        let prompt = |s: &str| {
            vec![PromptMessage {
                role: PromptRole::User,
                text: s.into(),
            }]
        };
        assert!(
            generator
                .generate_virtual(fallback(), prompt("hello"))
                .await
                .is_ok()
        );
        assert!(matches!(
            generator
                .generate_virtual(fallback(), prompt("partial"))
                .await,
            Err(GenerationError::Http(503))
        ));
    }

    #[tokio::test]
    async fn virtual_dispatch_never_requires_an_actor_or_executes_a_tool() {
        let provider: Arc<dyn GenerationProvider> = Arc::new(Fixture);
        let generator = ResponseGenerator::new([provider]).unwrap();
        let prompt = |text: &str| {
            vec![PromptMessage {
                role: PromptRole::User,
                text: text.into(),
            }]
        };
        let reply = generator
            .generate_virtual(preset(), prompt("hello"))
            .await
            .unwrap();
        assert_eq!(reply.segments[0].text, "reply");
        assert!(matches!(
            generator.generate_virtual(preset(), prompt("tool")).await,
            Err(GenerationError::Response(_))
        ));
        assert!(matches!(
            generator
                .generate_virtual(preset(), prompt("timeout"))
                .await,
            Err(GenerationError::DeadlineExceeded)
        ));
        let empty = ResponseGenerator::new([]).unwrap();
        assert!(matches!(
            empty.generate_virtual(preset(), prompt("hello")).await,
            Err(GenerationError::Unavailable(_))
        ));
    }
}
