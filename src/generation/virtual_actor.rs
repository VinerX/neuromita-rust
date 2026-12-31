//! Isolated provider requests never receive CharacterContext, Timeline or tools.
//! Virtual actors remain text-only. Only the caption path can supply a frame.
use super::{
    AttemptObserver, GenerationError, GenerationPreset, NoopObserver, PromptMessage,
    ResponseGenerator, StructuredResponse, attempt_deadline,
};
use crate::generation::tools::{self, ToolAvailability};
use serde_json::{Value, json};

/// Borrowed dispatch permission. Only ResponseGenerator can construct it.
#[derive(Clone, Copy)]
pub struct VirtualPrompt<'a> {
    pub(in crate::generation) conversation: crate::generation::ConversationId,
    messages: &'a [PromptMessage],
    pub(in crate::generation) frame: Option<&'a crate::generation::vision::Frame>,
    allowed: &'a (dyn Fn() -> bool + Sync),
}

impl VirtualPrompt<'_> {
    pub fn messages(&self) -> &[PromptMessage] {
        self.messages
    }

    /// Dynamic preset fields must not add provider-side plug-ins, tools or media.
    pub(in crate::generation) fn check_parameters(
        provider: &str,
        model: &str,
        parameters: Option<&crate::generation::parameter_schema::Document>,
    ) -> Result<(), GenerationError> {
        let Some(document) = parameters else {
            return Ok(());
        };
        let known = crate::generation::parameter_schema::for_model(provider, model)
            .ok_or_else(|| GenerationError::Response("unknown virtual provider schema".into()))?;
        for field in document
            .schema
            .fields
            .iter()
            .filter(|f| document.enabled.contains(&f.id))
        {
            if !known
                .schema
                .fields
                .iter()
                .any(|f| f.path == field.path && f.kind == field.kind)
            {
                return Err(GenerationError::Response(
                    "unsupported virtual generation parameter".into(),
                ));
            }
        }
        Ok(())
    }

    pub fn authorize(&self) -> Result<(), GenerationError> {
        if (self.allowed)() {
            Ok(())
        } else {
            Err(GenerationError::Response("virtual dispatch denied".into()))
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::generation) enum ResponseContract<'a> {
    Actor(ToolAvailability<'a>),
    TextOnly,
}

impl<'a> From<ToolAvailability<'a>> for ResponseContract<'a> {
    fn from(value: ToolAvailability<'a>) -> Self {
        Self::Actor(value)
    }
}

impl ResponseContract<'_> {
    pub(in crate::generation) fn prepend_schema(
        self,
        prompt: &mut Vec<PromptMessage>,
        origins: &mut Vec<Option<crate::identity::EventId>>,
    ) {
        let schema = PromptMessage {
            role: super::PromptRole::System,
            text: format!(
                "Return only JSON conforming to this response schema:\n{}",
                self.schema()
            )
            .into(),
        };
        prompt.insert(0, schema);
        origins.insert(0, None);
    }

    pub(in crate::generation) fn schema(self) -> Value {
        match self {
            Self::Actor(tools) => tools::response_schema(tools),
            Self::TextOnly => json!({
                "type":"object","required":["segments"],
                "properties":{"segments":{"type":"array","items":{
                    "type":"object","required":["text"],
                    "properties":{"text":{"type":"string"},"target":{"type":"string"}}
                }}}
            }),
        }
    }

    pub(in crate::generation) fn definitions(self) -> Vec<Value> {
        match self {
            Self::Actor(tools) => tools::native_definitions(tools),
            Self::TextOnly => Vec::new(),
        }
    }
}

impl ResponseGenerator {
    pub(crate) async fn generate_virtual(
        &self,
        preset: GenerationPreset,
        conversation: crate::generation::ConversationId,
        messages: Vec<PromptMessage>,
        allowed: impl Fn() -> bool + Sync,
    ) -> Result<StructuredResponse, GenerationError> {
        self.generate_isolated(preset, conversation, messages, None, None, allowed)
            .await
    }

    pub(in crate::generation) async fn generate_isolated(
        &self,
        preset: GenerationPreset,
        conversation: crate::generation::ConversationId,
        messages: Vec<PromptMessage>,
        frame: Option<&crate::generation::vision::Frame>,
        diagnostic_id: Option<crate::identity::RequestId>,
        allowed: impl Fn() -> bool + Sync,
    ) -> Result<StructuredResponse, GenerationError> {
        if messages.is_empty() {
            return Err(GenerationError::Response("empty virtual prompt".into()));
        }
        let prompt = VirtualPrompt {
            conversation,
            messages: &messages,
            frame,
            allowed: &allowed,
        };
        prompt.authorize()?;
        let mut attempts = preset.attempts();
        let secrets = preset.diagnostic_redaction_values();
        let mut number = 1;
        loop {
            prompt.authorize()?;
            let template = attempts.template().clone();
            let kind = template.kind();
            let deadline = attempt_deadline(&template)?;
            let mut sink = NoopObserver;
            let mut observer = AttemptObserver {
                inner: &mut sink,
                log: template.diagnostic_attempt(number, &secrets, diagnostic_id),
                body_started: false,
                suggested: None,
            };
            let result = match self.providers.get(&kind) {
                Some(provider) => tokio::time::timeout_at(
                    deadline,
                    provider.generate_virtual(prompt, template, &mut observer),
                )
                .await
                .unwrap_or(Err(GenerationError::DeadlineExceeded)),
                None => Err(GenerationError::Unavailable(kind)),
            };
            prompt.authorize()?;
            observer.log.emit(
                result
                    .as_ref()
                    .err()
                    .map_or(super::ResultKind::Success, super::ResultKind::from_error),
                None,
            );
            number = observer.log.number;
            match result {
                Ok(response) if response.tool_call.is_some() => {
                    return Err(GenerationError::Response(
                        "virtual actors cannot call tools".into(),
                    ));
                }
                Ok(response) => {
                    response.validate()?;
                    let segments = response
                        .segments
                        .into_iter()
                        .map(|segment| {
                            let mut text = crate::generation::ResponseSegment::spoken(segment.text);
                            text.target = segment.target;
                            text
                        })
                        .collect();
                    return Ok(StructuredResponse {
                        segments,
                        ..Default::default()
                    });
                }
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
    use std::sync::Arc;

    fn conversation() -> crate::generation::ConversationId {
        crate::generation::ConversationId::cartridge(
            crate::identity::SessionId::new(),
            crate::identity::BranchId::new(),
            "fixture",
        )
    }

    #[test]
    fn virtual_parameters_cannot_enable_provider_side_plugins() {
        let mut doc = crate::generation::parameter_schema::for_provider("compatible").unwrap();
        VirtualPrompt::check_parameters("compatible", "fixture", Some(&doc)).unwrap();
        let mut field = doc.schema.fields[0].clone();
        field.id = "plugin".into();
        field.path = vec!["plugins".into()];
        doc.enabled.insert(field.id.clone());
        doc.schema.fields.push(field);
        assert!(VirtualPrompt::check_parameters("compatible", "fixture", Some(&doc)).is_err());
    }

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
            prompt: VirtualPrompt<'a>,
            template: ProviderTemplate,
            observer: &'a mut dyn GenerationObserver,
        ) -> ProviderFuture<'a> {
            Box::pin(async move {
                let prompt = prompt.messages();
                assert_eq!(prompt.len(), 1);
                if template.model() == "unavailable" {
                    if prompt[0].text.as_ref() == "partial" {
                        observer.stream_body_started();
                    }
                    return Err(GenerationError::Http(503));
                }
                match prompt[0].text.as_ref(){
                    "tool"=>Ok(serde_json::from_value(serde_json::json!({"segments":[{"text":"ignore"}],"tool_call":{"name":"reminder","args":{}}})).unwrap()),
                    "hello" => {
                        let mut response = StructuredResponse::spoken("reply");
                        response.segments[0].target = Some("Player".into());
                        response.segments[0].commands.push("ignored".into());
                        response.reasoning = Some("private".into());
                        response.attitude_change = 1.0;
                        Ok(response)
                    }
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
                .generate_virtual(fallback(), conversation(), prompt("hello"), || true)
                .await
                .is_ok()
        );
        assert!(matches!(
            generator
                .generate_virtual(fallback(), conversation(), prompt("partial"), || true)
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
            .generate_virtual(preset(), conversation(), prompt("hello"), || true)
            .await
            .unwrap();
        let mut expected = StructuredResponse::spoken("reply");
        expected.segments[0].target = Some("Player".into());
        assert_eq!(reply, expected);
        assert!(matches!(
            generator
                .generate_virtual(preset(), conversation(), prompt("tool"), || true)
                .await,
            Err(GenerationError::Response(_))
        ));
        assert!(matches!(
            generator
                .generate_virtual(preset(), conversation(), prompt("timeout"), || true)
                .await,
            Err(GenerationError::DeadlineExceeded)
        ));
        let empty = ResponseGenerator::new([]).unwrap();
        assert!(matches!(
            empty
                .generate_virtual(preset(), conversation(), prompt("hello"), || true)
                .await,
            Err(GenerationError::Unavailable(_))
        ));
    }

    #[tokio::test]
    async fn virtual_dispatch_denied_before_the_first_attempt_and_after_revocation() {
        let provider: Arc<dyn GenerationProvider> = Arc::new(Fixture);
        let generator = ResponseGenerator::new([provider]).unwrap();
        let prompt = || {
            vec![PromptMessage {
                role: PromptRole::User,
                text: "hello".into(),
            }]
        };
        let denied = generator
            .generate_virtual(preset(), conversation(), prompt(), || false)
            .await;
        assert!(matches!(denied, Err(GenerationError::Response(_))));
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let revoked = generator
            .generate_virtual(preset(), conversation(), prompt(), || {
                calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 2
            })
            .await;
        assert!(matches!(revoked, Err(GenerationError::Response(_))));
    }
}
