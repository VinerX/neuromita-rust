use super::{
    GenerationError, GenerationInput, PromptMessage, PromptRole,
    conversation::{LlmConversation, LlmRole},
    live_multimodal::{LiveDialect, LiveMedia},
    tools::{self, ToolAvailability},
};
use crate::identity::EventId;

pub(super) struct TextPrompt<'a> {
    pub messages: Vec<PromptMessage>,
    pub origins: Vec<Option<EventId>>,
    pub tools: ToolAvailability<'a>,
}

impl GenerationInput {
    /// Text shared by all providers before schema injection and message transforms.
    /// Native exchanges and media stay in the wire codecs. No assets are read here.
    pub fn text_prompt(&self) -> Vec<PromptMessage> {
        self.assemble_text(self.conversation()).messages
    }

    pub(super) fn provider_prompt(
        &self,
        dialect: LiveDialect,
    ) -> Result<(TextPrompt<'_>, Option<LiveMedia>), GenerationError> {
        let conversation = self.conversation();
        let media = LiveMedia::prepare_with_history(
            &conversation,
            &self.context.view,
            self.assets.as_deref(),
            dialect,
            self.history_image_keep_recent,
        )?;
        Ok((self.assemble_text(conversation), media))
    }

    fn conversation(&self) -> LlmConversation {
        LlmConversation::from_context_with_window(
            &self.context,
            &self.prepared_knowledge,
            self.history_window.as_ref(),
        )
    }

    fn assemble_text(&self, conversation: LlmConversation) -> TextPrompt<'_> {
        let mut tools = ToolAvailability::for_context(&self.tool_settings, &self.context);
        tools.image_description = self.image_target.is_some();
        let caption = tools.image_description.then(|| format!(
            "In the final JSON response include image_description for the single current image. Describe visible facts briefly in the dialogue language (at most {} characters). Keep it separate from speech. Omit it on intermediate tool calls.",
            super::provider::MAX_CAPTION_CHARS
        ));
        let system = tools::advertisement(tools)
            .into_iter()
            .chain(conversation.system_segments(&self.context, self.prompt.as_ref()))
            .chain(tools.skill_sections())
            .chain(caption)
            .map(|text| {
                (
                    PromptMessage {
                        role: PromptRole::System,
                        text: text.into(),
                    },
                    None,
                )
            });
        let history = conversation.messages.into_iter().map(|message| {
            let role = match message.role {
                LlmRole::User => PromptRole::User,
                LlmRole::Assistant => PromptRole::Assistant,
            };
            (
                PromptMessage {
                    role,
                    text: message.text.into(),
                },
                message.source,
            )
        });
        let tools_history = self
            .tool_history
            .iter()
            .cloned()
            .map(|message| (message, None));
        let (messages, origins) = system.chain(history).chain(tools_history).unzip();
        TextPrompt {
            messages,
            origins,
            tools,
        }
    }
}
