//! Unity cartridge protocol v1. Validation describes an inserted cartridge only.
//! It does not register a Core character, execute effects, or authorize a reply.
//! Keep the prompt and session out of ordinary character context and logs.

use serde_json::{Map, Value};
use std::collections::HashSet;
use std::fmt;

type Object = Map<String, Value>;

/// A validated view of a single insertion. The caller must still check that the
/// insertion is current at delivery time. A session token is not a character ID.
pub struct CartridgeSession<'a> {
    pub character_id: &'a str,
    pub session: &'a str,
    pub group_dialogue: bool,
    pub prompt: &'a str,
    pub history_messages: usize,
    pub context_characters: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CartridgeError {
    MissingContext,
    ProtocolVersion,
    Disabled,
    InvalidSession,
    CatalogVersion,
    CatalogSize,
    InvalidDefinition,
    DuplicateIdentity,
    InvalidLimits,
    InvalidItem,
    InvalidEffect,
    IdentityMismatch,
}

impl fmt::Display for CartridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingContext => "Missing cartridge context",
            Self::ProtocolVersion => "Unsupported cartridge protocol",
            Self::Disabled => "Cartridge AI is disabled",
            Self::InvalidSession => "Invalid cartridge session",
            Self::CatalogVersion => "Unsupported cartridge catalog version",
            Self::CatalogSize => "Invalid cartridge catalog size",
            Self::InvalidDefinition => "Invalid cartridge definition",
            Self::DuplicateIdentity => "Duplicate cartridge identity",
            Self::InvalidLimits => "Invalid cartridge context limits",
            Self::InvalidItem => "Invalid or ambiguous cartridge item mapping",
            Self::InvalidEffect => "Invalid, duplicate or unsupported cartridge effect",
            Self::IdentityMismatch => "Cartridge identity does not match the inserted item",
        })
    }
}

impl std::error::Error for CartridgeError {}

fn legacy(character: &str) -> bool {
    matches!(character, "Cart_portal" | "Cart_divan")
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.as_bytes()[0].is_ascii_lowercase()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn text<'a>(obj: &'a Object, key: &str) -> Option<&'a str> {
    obj.get(key)?.as_str().filter(|s| !s.trim().is_empty())
}

fn list<'a>(obj: &'a Object, key: &str) -> Option<&'a [Value]> {
    match obj.get(key) {
        None => Some(&[]),
        Some(value) => value.as_array().map(Vec::as_slice),
    }
}

fn integer(obj: &Object, key: &str, default: usize) -> Option<usize> {
    match obj.get(key) {
        None => Some(default),
        Some(value) => usize::try_from(value.as_u64()?).ok(),
    }
}

impl<'a> CartridgeSession<'a> {
    pub const PROTOCOL_VERSION: u64 = 1;
    pub const MAX_HISTORY: usize = 40;

    pub fn valid_character(character: &str) -> bool {
        legacy(character) || character.strip_prefix("Cartridge_").is_some_and(valid_id)
    }

    pub fn recognizes(character: &str) -> bool {
        character.starts_with("Cartridge_") || legacy(character)
    }

    /// Classify before decoding a closed CharacterId. Ordinary turns never
    /// inherit a catalog, even if a client supplied one in their context.
    pub fn from_context(
        character: &'a str,
        context: &'a Map<String, Value>,
    ) -> Result<Option<Self>, CartridgeError> {
        if !Self::recognizes(character) {
            return Ok(None);
        }
        let payload = context
            .get("cartridge")
            .ok_or(CartridgeError::MissingContext)?;
        Self::validate(character, payload).map(Some)
    }

    /// Validate context.cartridge, including unselected rows. Ignore Unity's
    /// computed CharacterId field and derive the exact identity from id/legacyCharacter.
    pub fn validate(character: &'a str, payload: &'a Value) -> Result<Self, CartridgeError> {
        use CartridgeError::*;
        let obj = payload.as_object().ok_or(MissingContext)?;
        if obj.get("version").and_then(Value::as_u64) != Some(Self::PROTOCOL_VERSION) {
            return Err(ProtocolVersion);
        }
        if obj.get("ai_enabled").and_then(Value::as_bool) != Some(true) {
            return Err(Disabled);
        }
        let session = obj
            .get("session")
            .and_then(Value::as_str)
            .filter(|s| (1..=128).contains(&s.chars().count()))
            .ok_or(InvalidSession)?;
        let group_dialogue = match obj.get("group_dialogue") {
            None => false,
            Some(v) => v.as_bool().ok_or(InvalidSession)?,
        };
        let inserted = text(obj, "id").ok_or(IdentityMismatch)?;
        let catalog = obj
            .get("catalog")
            .and_then(Value::as_object)
            .ok_or(CatalogVersion)?;
        if catalog.get("version").and_then(Value::as_u64) != Some(1) {
            return Err(CatalogVersion);
        }
        let rows = catalog
            .get("cartridges")
            .and_then(Value::as_array)
            .filter(|rows| rows.len() <= 128)
            .ok_or(CatalogSize)?;
        let mut ids = HashSet::new();
        let mut legacy_ids = HashSet::new();
        let mut items = HashSet::new();
        let mut effects = HashSet::new();
        let mut selected = None;
        for value in rows {
            let row = value.as_object().ok_or(InvalidDefinition)?;
            let id = text(row, "id")
                .filter(|id| valid_id(id))
                .ok_or(InvalidDefinition)?;
            if !ids.insert(id) {
                return Err(DuplicateIdentity);
            }
            let matches_character = match row.get("legacyCharacter") {
                None | Some(Value::Null) => character.strip_prefix("Cartridge_") == Some(id),
                Some(Value::String(name)) if name.is_empty() => {
                    character.strip_prefix("Cartridge_") == Some(id)
                }
                Some(Value::String(name)) if legacy(name) => {
                    if !legacy_ids.insert(name) {
                        return Err(DuplicateIdentity);
                    }
                    name == character
                }
                _ => return Err(InvalidDefinition),
            };
            text(row, "title").ok_or(InvalidDefinition)?;
            text(row, "record").ok_or(InvalidDefinition)?;
            let prompt = text(row, "prompt").ok_or(InvalidDefinition)?;
            let history_messages = integer(row, "historyMessages", 12).ok_or(InvalidLimits)?;
            let context_characters =
                integer(row, "contextCharacters", 12000).ok_or(InvalidLimits)?;
            // Unity string.Length counts UTF-16 code units, including surrogate pairs.
            let length = prompt.encode_utf16().count();
            if !(2..=Self::MAX_HISTORY).contains(&history_messages)
                || !(1000..=32000).contains(&context_characters)
                || length > 16000
                || length + 1000 > context_characters
            {
                return Err(InvalidLimits);
            }
            for item in list(row, "itemNames").ok_or(InvalidItem)? {
                let name = item
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or(InvalidItem)?;
                if !items.insert(name) {
                    return Err(InvalidItem);
                }
            }
            for effect in list(row, "effects").ok_or(InvalidEffect)? {
                let key = validate_effect(effect).ok_or(InvalidEffect)?;
                if !effects.insert(key) {
                    return Err(InvalidEffect);
                }
            }
            if id == inserted && matches_character {
                selected = Some(Self {
                    character_id: character,
                    session,
                    group_dialogue,
                    prompt,
                    history_messages,
                    context_characters,
                });
            }
        }
        selected.ok_or(IdentityMismatch)
    }
}

fn number(obj: &Object, key: &str, default: f64, min: f64, max: f64) -> Option<f64> {
    let n = match obj.get(key) {
        None => default,
        Some(value) => value.as_f64()?,
    };
    (min..=max).contains(&n).then_some(n)
}

// Effect metadata is validated as data only. Unity owns activation and presentation.
fn validate_effect(value: &Value) -> Option<&str> {
    let effect = value.as_object()?;
    let id = text(effect, "id").filter(|id| valid_id(id))?;
    text(effect, "title")?;
    let permanent = effect
        .get("permanent")
        .map_or(Some(false), Value::as_bool)?;
    let target = effect.get("target").map_or(Some("player"), Value::as_str)?;
    let magnitude = number(effect, "magnitude", 1., f32::MIN as f64, f32::MAX as f64)?;
    let duration = number(effect, "durationSeconds", 0., 0., 86400.)?;
    number(effect, "radius", 8., 1., 30.)?;
    number(effect, "cooldownSeconds", 0., 0., 86400.)?;
    number(effect, "riseSeconds", 4., 0., 3600.)?;
    number(effect, "releaseSeconds", 7., 0., 3600.)?;
    if !(1..=3).contains(&integer(effect, "slotCost", 1)?) {
        return None;
    }
    if let Some(v) = effect.get("presentationId").filter(|v| !v.is_null()) {
        let name = v.as_str()?;
        if !name.is_empty() && !valid_id(name) {
            return None;
        }
    }
    let valid = match (text(effect, "type")?, permanent, target) {
        ("player.speed", false, "player") => (0.5..=2.).contains(&magnitude),
        ("mita.calm", false, "nearby" | "selected") => (0.1..=5.).contains(&magnitude),
        ("animation.unlock", true, "player") => text(effect, "animation").is_some(),
        ("player.heal", false, "player") => {
            magnitude as f32 > 0.
                && magnitude <= 1.
                && duration == 0.
                && !effect
                    .get("allowEmptyTargets")
                    .map_or(Some(false), Value::as_bool)?
        }
        ("cognition.dispel", false, "nearby") => {
            magnitude as f32 > 0.
                && magnitude <= 1.
                && duration == 0.
                && match effect.get("effectId") {
                    None | Some(Value::Null) => true,
                    Some(id) => id.as_str() == Some(""),
                }
        }
        ("cognition.area", false, "nearby" | "pair") => {
            let topic = effect
                .get("topic")
                .filter(|v| !v.is_null())
                .map_or(Some(""), Value::as_str)?;
            text(effect, "effectId").is_some()
                && topic.encode_utf16().count() <= 200
                && magnitude as f32 > 0.
                && magnitude <= 1.
                && duration as f32 > 0.
                && duration <= 3600.
        }
        _ => false,
    };
    valid.then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CHARACTER: &str = "Cartridge_probe";

    fn payload() -> Value {
        json!({
            "version": 1, "id": "probe", "session": "synthetic", "ai_enabled": true,
            "catalog": {"version": 1, "cartridges": [{
                "id": "probe", "title": "Synthetic", "record": "Record", "prompt": "Synthetic cartridge."
            }]}
        })
    }

    fn row(data: &mut Value) -> &mut Value {
        &mut data["catalog"]["cartridges"][0]
    }

    fn rejected(data: &Value, error: CartridgeError) {
        assert_eq!(
            CartridgeSession::validate(CHARACTER, data).err(),
            Some(error)
        );
    }

    #[test]
    fn valid_cart_plan_shape_and_ordinary_turn_isolation() {
        let context = json!({"cartridge":payload()});
        let context = context.as_object().unwrap();
        let cart = CartridgeSession::from_context(CHARACTER, context)
            .unwrap()
            .unwrap();
        assert_eq!((cart.character_id, cart.session), (CHARACTER, "synthetic"));
        assert_eq!(cart.prompt, "Synthetic cartridge.");
        for field in ["title", "record"] {
            let mut invalid = payload();
            invalid["catalog"]["cartridges"][0][field] = json!(" ");
            assert_eq!(
                CartridgeSession::validate(CHARACTER, &invalid).err(),
                Some(CartridgeError::InvalidDefinition)
            );
        }
        assert_eq!(
            (cart.history_messages, cart.context_characters),
            (12, 12000)
        );
        assert!(!cart.group_dialogue);
        for ordinary in ["Kind", "Cart_custom", "cartridge_probe"] {
            assert!(
                CartridgeSession::from_context(ordinary, context)
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(
            CartridgeSession::from_context(CHARACTER, &Map::new()).err(),
            Some(CartridgeError::MissingContext)
        );
    }

    #[test]
    fn selected_row_and_legacy_names_are_exact() {
        let mut data = payload();
        data["group_dialogue"] = json!(true);
        data["catalog"]["cartridges"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "id":"seat", "title":"Seat", "record":"Recorded", "prompt":"Second",
                "legacyCharacter":"Cart_divan", "historyMessages":2, "contextCharacters":1006
            }));
        data["id"] = json!("seat");
        let cart = CartridgeSession::validate("Cart_divan", &data).unwrap();
        assert_eq!(
            (cart.prompt, cart.history_messages, cart.context_characters),
            ("Second", 2, 1006)
        );
        assert!(cart.group_dialogue);
        for wrong in [
            CHARACTER,
            "Cartridge_seat",
            "Cart_portal",
            "Cart_custom",
            "Crazy",
        ] {
            assert_eq!(
                CartridgeSession::validate(wrong, &data).err(),
                Some(CartridgeError::IdentityMismatch)
            );
        }
        row(&mut data)["legacyCharacter"] = json!("Cart_divan");
        rejected(&data, CartridgeError::DuplicateIdentity);
        row(&mut data)["legacyCharacter"] = json!("Cart_portal");
        data["id"] = json!("probe");
        assert!(CartridgeSession::validate("Cart_portal", &data).is_ok());
    }

    #[test]
    fn invalid_envelopes_do_not_enable_ai() {
        use CartridgeError::*;
        for (field, value, error) in [
            ("version", json!(true), ProtocolVersion),
            ("version", json!(2), ProtocolVersion),
            ("session", json!(""), InvalidSession),
            ("session", json!("x".repeat(129)), InvalidSession),
            ("session", json!(123), InvalidSession),
            ("group_dialogue", json!(1), InvalidSession),
            ("ai_enabled", json!(1), Disabled),
            ("ai_enabled", json!(false), Disabled),
            ("id", json!("Probe"), IdentityMismatch),
            ("id", json!("missing"), IdentityMismatch),
        ] {
            let mut data = payload();
            data[field] = value;
            rejected(&data, error);
        }
        let mut data = payload();
        data["catalog"]["version"] = json!(2);
        rejected(&data, CatalogVersion);
        data = payload();
        data["catalog"]["cartridges"] = json!(vec![Value::Null; 129]);
        rejected(&data, CatalogSize);
    }

    #[test]
    fn bounds_and_json_types_are_checked_before_use() {
        use CartridgeError::*;
        for (field, value, error) in [
            ("id", json!("a".repeat(65)), InvalidDefinition),
            ("id", json!("../probe"), InvalidDefinition),
            ("id", json!("a\n"), InvalidDefinition),
            ("id", json!("2a"), InvalidDefinition),
            ("legacyCharacter", json!("Crazy"), InvalidDefinition),
            ("record", json!("  "), InvalidDefinition),
            ("title", Value::Null, InvalidDefinition),
            ("prompt", json!(""), InvalidDefinition),
            ("historyMessages", json!(true), InvalidLimits),
            ("historyMessages", json!(41), InvalidLimits),
            ("contextCharacters", json!(1000), InvalidLimits),
            ("contextCharacters", json!(32001), InvalidLimits),
            ("prompt", json!("🌐".repeat(5501)), InvalidLimits),
            ("itemNames", Value::Null, InvalidItem),
            ("effects", json!({}), InvalidEffect),
        ] {
            let mut data = payload();
            row(&mut data)[field] = value;
            rejected(&data, error);
        }
        let mut data = payload();
        row(&mut data)["contextCharacters"] = json!(32000);
        row(&mut data)["prompt"] = json!("x".repeat(16000));
        assert!(CartridgeSession::validate(CHARACTER, &data).is_ok());
        row(&mut data)["prompt"] = json!("x".repeat(16001));
        rejected(&data, InvalidLimits);
    }

    #[test]
    fn unselected_rows_cannot_hide_ambiguous_mappings() {
        let mut data = payload();
        row(&mut data)["itemNames"] = json!(["Case"]);
        row(&mut data)["effects"] = json!([{"id":"run","type":"player.speed","title":"Run"}]);
        let duplicate = row(&mut data).clone();
        data["catalog"]["cartridges"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        rejected(&data, CartridgeError::DuplicateIdentity);
        data["catalog"]["cartridges"][1]["id"] = json!("other");
        rejected(&data, CartridgeError::InvalidItem);
        data["catalog"]["cartridges"][1]["itemNames"] = json!(["case"]);
        rejected(&data, CartridgeError::InvalidEffect);
        data["catalog"]["cartridges"][1]["effects"][0]["id"] = json!("other_run");
        assert!(CartridgeSession::validate(CHARACTER, &data).is_ok());
    }

    #[test]
    fn effect_constraints_are_per_kind_and_per_target() {
        let mut data = payload();
        row(&mut data)["effects"] = json!([
            {"id":"speed","type":"player.speed","title":"Speed","magnitude":2},
            {"id":"calm","type":"mita.calm","target":"selected","title":"Calm"},
            {"id":"dance","type":"animation.unlock","permanent":true,"animation":"dance","title":"Dance"},
            {"id":"focus","type":"cognition.area","target":"nearby","durationSeconds":20,"effectId":"topic_fixation","title":"Focus"},
            {"id":"relay","type":"cognition.area","target":"pair","durationSeconds":20,"effectId":"emotional_resonance","title":"Relay"},
            {"id":"heal","type":"player.heal","target":"player","magnitude":0.25,"title":"Heal"},
            {"id":"dispersion","type":"cognition.dispel","target":"nearby","effectId":"","cooldownSeconds":180,"title":"Dispel"}
        ]);
        assert!(CartridgeSession::validate(CHARACTER, &data).is_ok());
        for (index, key, value) in [
            (0, "type", json!("run.code")),
            (0, "magnitude", json!(2.1)),
            (0, "slotCost", json!(false)),
            (0, "radius", json!(31)),
            (0, "presentationId", json!("bad/id")),
            (0, "cooldownSeconds", json!(-1)),
            (1, "target", json!("player")),
            (1, "magnitude", json!(0)),
            (2, "permanent", json!(false)),
            (2, "animation", json!(" ")),
            (3, "topic", json!("x".repeat(201))),
            (3, "durationSeconds", json!(0)),
            (3, "effectId", Value::Null),
            (3, "magnitude", json!(0)),
            (3, "target", json!("selected")),
            (4, "effectId", json!("")),
            (5, "target", json!("nearby")),
            (5, "allowEmptyTargets", json!(true)),
            (5, "durationSeconds", json!(1)),
            (5, "magnitude", json!(0)),
            (6, "target", json!("pair")),
            (6, "permanent", json!(true)),
            (6, "effectId", json!("focus")),
            (6, "effectId", json!(false)),
            (6, "durationSeconds", json!(1)),
            (6, "magnitude", json!(1.1)),
        ] {
            let mut invalid = data.clone();
            row(&mut invalid)["effects"][index][key] = value;
            rejected(&invalid, CartridgeError::InvalidEffect);
        }
    }
}
