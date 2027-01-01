//! OpenCode Go routing is an HTTP concern, independent of the selected JSON dialect.
use super::openai::{JsonOutput, OpenAiProtocol};
use crate::identity::{ActorId, BranchId, SessionId};
use ring::digest::{Context, SHA256};

pub(super) const SESSION_HEADER: &str = "x-opencode-session";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Gateway {
    Go,
    Zen,
}

impl Gateway {
    pub(super) fn models(self) -> &'static str {
        match self {
            Self::Go => "/inference/go/v1/models",
            Self::Zen => "/inference/v1/models",
        }
    }

    // Inspect the original spelling before URL parsing can strip whitespace or dot segments.
    pub(super) fn identify(endpoint: &str) -> Option<(Self, OpenAiProtocol)> {
        let rest = endpoint.strip_prefix("https://opencode.ai")?;
        let (prefix, action) = rest
            .strip_prefix(":443")
            .unwrap_or(rest)
            .split_once("/v1/")?;
        let gateway = match prefix {
            "/inference/go/openai" | "/zen/go" | "/zen/go/openai" => Self::Go,
            "/inference/openai" | "/zen" | "/zen/openai" => Self::Zen,
            _ => return None,
        };
        let protocol = match action {
            "chat/completions" => OpenAiProtocol::Compatible,
            "responses" => OpenAiProtocol::Responses,
            _ => return None,
        };
        Some((gateway, protocol))
    }
}

// DeepSeek thinking with native tools requires replaying provider reasoning on
// subsequent turns. Our history deliberately retains only visible dialogue.
pub(super) fn uses_structured_tools(endpoint: &str, protocol: OpenAiProtocol, model: &str) -> bool {
    protocol == OpenAiProtocol::Compatible
        && matches!(
            Gateway::identify(endpoint),
            Some((_, OpenAiProtocol::Compatible))
        )
        && model
            .rsplit('/')
            .next()
            .is_some_and(|id| id.starts_with("deepseek-"))
}

pub(super) fn chat_output(
    endpoint: &str,
    protocol: OpenAiProtocol,
    output: JsonOutput,
) -> JsonOutput {
    if protocol == OpenAiProtocol::Compatible
        && output == JsonOutput::Schema
        && matches!(
            Gateway::identify(endpoint),
            Some((_, OpenAiProtocol::Compatible))
        )
    {
        JsonOutput::Object
    } else {
        output
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConversationId([u8; 16]);

impl ConversationId {
    pub(super) fn dialogue(session: SessionId, branch: BranchId, actor: ActorId) -> Self {
        Self::derive(b"dialogue", session, branch, actor.0.as_bytes())
    }

    pub(super) fn caption(session: SessionId, branch: BranchId, actor: ActorId) -> Self {
        Self::derive(b"caption", session, branch, actor.0.as_bytes())
    }

    pub(crate) fn cartridge(session: SessionId, branch: BranchId, character: &str) -> Self {
        Self::derive(b"cartridge", session, branch, character.as_bytes())
    }

    fn derive(kind: &[u8], session: SessionId, branch: BranchId, owner: &[u8]) -> Self {
        let mut digest = Context::new(&SHA256);
        digest.update(b"neuromita/opencode/session/v1/");
        digest.update(kind);
        digest.update(&[0]);
        digest.update(session.0.as_bytes());
        digest.update(branch.0.as_bytes());
        digest.update(owner);
        let mut id = [0; 16];
        id.copy_from_slice(&digest.finish().as_ref()[..16]);
        Self(id)
    }

    pub(super) fn header_for(self, endpoint: &str) -> Option<String> {
        matches!(Gateway::identify(endpoint), Some((Gateway::Go, _)))
            .then(|| uuid::Uuid::from_bytes(self.0).simple().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    const CURRENT: &str = "https://opencode.ai/inference/go/openai/v1/chat/completions";

    #[test]
    fn exact_generation_urls_share_a_conversation() {
        let id = ConversationId::dialogue(SessionId::new(), BranchId::new(), ActorId::new());
        let expected = id.header_for(CURRENT).unwrap();
        assert_eq!(expected.len(), 32);
        assert!(expected.bytes().all(|b| b.is_ascii_hexdigit()));
        for port in ["", ":443"] {
            for prefix in ["inference/go/openai", "zen/go", "zen/go/openai"] {
                for action in ["chat/completions", "responses"] {
                    let url = format!("https://opencode.ai{port}/{prefix}/v1/{action}");
                    assert_eq!(id.header_for(&url).as_ref(), Some(&expected));
                }
            }
        }
    }

    #[test]
    fn no_session_for_models_or_lookalikes() {
        let id = ConversationId::cartridge(SessionId::new(), BranchId::new(), "fixture");
        assert_eq!(SESSION_HEADER, "x-opencode-session");
        for url in [
            format!("https://opencode.ai{}", Gateway::Go.models()),
            CURRENT.replace("https:", "http:"),
            CURRENT.replace(".ai/", ".ai:8443/"),
            CURRENT.replace(".ai/", ".ai.example/"),
            CURRENT.replace(".ai/", ".ai@elsewhere.invalid/"),
            CURRENT.replace("opencode", "user@opencode"),
            CURRENT.replace("/go/", "/x/../go/"),
            CURRENT.replace("openai/", ""),
            CURRENT.replace("/v1/", "/v1//"),
            CURRENT.replace("go/", "%67o/"),
            format!("{CURRENT}/"),
            format!("{CURRENT}?key=fixture"),
            format!("{CURRENT}#fragment"),
            format!(" {CURRENT}"),
            "https://api.openai.com/v1/responses".into(),
            "https://opencode.ai/zen/v1/chat/completions".into(),
        ] {
            assert!(id.header_for(&url).is_none(), "{url}");
        }
    }

    #[test]
    fn stable_per_owner_branch_and_purpose() {
        let session = SessionId(Uuid::from_u128(1));
        let branch = BranchId(Uuid::from_u128(2));
        let actor = ActorId(Uuid::from_u128(3));
        let dialogue = ConversationId::dialogue(session, branch, actor);
        let caption = ConversationId::caption(session, branch, actor);
        let cartridge = ConversationId::cartridge(session, branch, "fixture");
        assert_eq!(
            dialogue.header_for(CURRENT).unwrap(),
            "419f4323bc6af37fd0aa03f635786aa2"
        );
        assert!(dialogue == ConversationId::dialogue(session, branch, actor));
        assert!(dialogue != ConversationId::dialogue(SessionId::new(), branch, actor));
        assert!(dialogue != ConversationId::dialogue(session, BranchId::new(), actor));
        assert!(dialogue != ConversationId::dialogue(session, branch, ActorId::new()));
        assert!(caption == ConversationId::caption(session, branch, actor));
        assert!(cartridge == ConversationId::cartridge(session, branch, "fixture"));
        assert!(cartridge != ConversationId::cartridge(session, branch, "other"));
        assert!(dialogue != caption && dialogue != cartridge && caption != cartridge);
        assert!(!cartridge.header_for(CURRENT).unwrap().contains("fixture"));
    }
}
