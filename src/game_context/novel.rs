use serde_json::{Map, Value, json};

use crate::{
    generation::StructuredResponse,
    turn::{ResponseSegment, SegmentIntent},
};

pub(crate) const VERSION: u64 = 1;
const ROOMS: &[&str] = &["corridor", "hall", "kitchen", "bedroom"];
const POSES: &[&str] = &["neutral", "happy", "sad", "angry", "surprised", "ring"];

fn known(value: Option<&Value>, choices: &[&str]) -> Option<Value> {
    let value = value?;
    choices.contains(&value.as_str()?).then(|| value.clone())
}

fn bounded(value: &Value, low: f64, high: f64) -> Option<Value> {
    let number = value.as_f64()?.clamp(low, high);
    Some(json!(number))
}

fn numeric_fields(
    payload: &Map<String, Value>,
    limits: &[(&str, f64, f64)],
) -> Option<Map<String, Value>> {
    let mut result = Map::new();
    for (name, low, high) in limits {
        if let Some(value) = payload.get(*name) {
            result.insert((*name).into(), bounded(value, *low, *high)?);
        }
    }
    Some(result)
}

fn transform(payload: &Map<String, Value>) -> Option<Map<String, Value>> {
    if !["x", "y", "scale"]
        .iter()
        .any(|name| payload.contains_key(*name))
    {
        return None;
    }
    numeric_fields(
        payload,
        &[
            ("x", -0.35, 0.35),
            ("y", -0.2, 0.2),
            ("scale", 0.6, 1.5),
            ("duration", 0.0, 3.0),
        ],
    )
}

fn tint(payload: &Map<String, Value>) -> Option<Map<String, Value>> {
    if !payload.contains_key("color") && !payload.contains_key("opacity") {
        return None;
    }
    let mut result = numeric_fields(payload, &[("opacity", 0.15, 1.0), ("duration", 0.0, 3.0)])?;
    if let Some(color) = payload.get("color") {
        let color = color.as_str()?;
        if color.len() != 7
            || !color.starts_with('#')
            || !color.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        result.insert("color".into(), json!(color.to_ascii_uppercase()));
    }
    Some(result)
}

fn visual(payload: &Map<String, Value>, shake: bool) -> Option<Map<String, Value>> {
    let mut result = Map::new();
    if !shake {
        result.insert(
            "effect".into(),
            known(payload.get("effect"), &["flash", "pulse", "tilt", "reset"])?,
        );
    }
    let (maximum, default) = if shake { (0.03, 0.012) } else { (1.0, 0.5) };
    for (name, maximum, default) in [("strength", maximum, default), ("duration", 2.0, 0.5)] {
        let value = match payload.get(name) {
            Some(value) => bounded(value, 0.0, maximum)?,
            None => json!(default),
        };
        result.insert(name.into(), value);
    }
    Some(result)
}

pub(crate) fn scene_state(value: Option<&Value>) -> Result<Value, &'static str> {
    let scene = value
        .and_then(Value::as_object)
        .ok_or("Missing 2D novel context")?;
    if scene.get("version").and_then(Value::as_u64) != Some(VERSION) {
        return Err("Unsupported 2D novel protocol");
    }
    if scene
        .get("session")
        .and_then(Value::as_str)
        .is_none_or(|session| session.is_empty() || session.chars().count() > 128)
    {
        return Err("Missing novel session");
    }
    let mut state = Map::new();
    for name in ["player_room", "mita_room"] {
        state.insert(
            name.into(),
            known(scene.get(name), ROOMS).ok_or("Unknown novel room")?,
        );
    }
    state.insert(
        "pose".into(),
        known(scene.get("pose"), POSES).ok_or("Unknown novel pose")?,
    );
    for (name, sanitize, required) in [
        (
            "transform",
            transform as fn(&Map<String, Value>) -> Option<Map<String, Value>>,
            &["x", "y", "scale"][..],
        ),
        ("appearance", tint, &["color", "opacity"][..]),
    ] {
        if let Some(value) = scene.get(name) {
            let mut fields = value
                .as_object()
                .and_then(sanitize)
                .ok_or("Invalid novel presentation state")?;
            if !required.iter().all(|key| fields.contains_key(*key)) {
                return Err("Incomplete novel presentation state");
            }
            fields.retain(|key, _| required.contains(&key.as_str()));
            state.insert(name.into(), Value::Object(fields));
        }
    }
    Ok(Value::Object(state))
}

fn intent(mut value: SegmentIntent) -> Option<SegmentIntent> {
    value.payload = match value.kind.as_str() {
        "novel.pose" => Map::from_iter([("pose".into(), known(value.payload.get("pose"), POSES)?)]),
        "novel.move" => Map::from_iter([("room".into(), known(value.payload.get("room"), ROOMS)?)]),
        "novel.transform" => transform(&value.payload)?,
        "novel.tint" => tint(&value.payload)?,
        "novel.shake" => visual(&value.payload, true)?,
        "novel.effect" => visual(&value.payload, false)?,
        _ => return None,
    };
    Some(value)
}

pub(crate) fn sanitize_response(response: StructuredResponse) -> StructuredResponse {
    StructuredResponse {
        segments: response
            .segments
            .into_iter()
            .take(24)
            .map(|segment| ResponseSegment {
                text: segment.text.chars().take(4000).collect(),
                emotions: segment
                    .emotions
                    .into_iter()
                    .filter(|emotion| POSES.contains(&emotion.as_str()))
                    .collect(),
                intents: segment.intents.into_iter().filter_map(intent).collect(),
                ..ResponseSegment::default()
            })
            .collect(),
        ..StructuredResponse::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn novel_state_validates_version_rooms_pose_and_visual_properties() {
        let wire = json!({"version":1,"session":"test","player_room":"hall","mita_room":"bedroom","pose":"ring",
            "transform":{"x":0.8,"y":0.1,"scale":0.8},"appearance":{"color":"#ffaacc","opacity":1.0}});
        let state = scene_state(Some(&wire)).unwrap();
        assert_eq!(state["transform"]["x"], 0.35);
        assert_eq!(state["appearance"]["color"], "#FFAACC");
        assert_eq!(state["mita_room"], "bedroom");
        for (key, value) in [
            ("version", json!(2)),
            ("session", json!("")),
            ("mita_room", json!("jail")),
            ("pose", json!([])),
            ("transform", json!({"x":0})),
            ("appearance", json!({"color":"bad","opacity":1})),
        ] {
            let mut invalid = wire.clone();
            invalid[key] = value;
            assert!(scene_state(Some(&invalid)).is_err(), "{key}");
        }
    }

    #[test]
    fn novel_response_preserves_only_valid_visual_intents_and_dialogue() {
        let response = StructuredResponse::parse(&json!({"segments":[{"text":"Hello", "emotions":["happy","unknown"], "animations":["patting"], "intents":[
            {"type":"novel.pose","payload":{"pose":"ring","extra":1}},
            {"type":"novel.move","payload":{"room":"kitchen"}},
            {"type":"novel.move","payload":{"room":"jail"}},
            {"type":"novel.transform","payload":{"x":0.8,"scale":1.3}},
            {"type":"novel.tint","payload":{"color":"#ffaacc","opacity":0}},
            {"type":"novel.shake","payload":{"strength":9,"duration":9}},
            {"type":"novel.effect","payload":{"effect":"pulse"}},
            {"type":"novel.effect","payload":{"effect":"invalid"}},
            {"type":"inventory.collect","payload":{"item":"ring"}}
        ]}],"attitude_change":4,"memory_add":["high|test"]}).to_string()).unwrap();
        let response = sanitize_response(response);
        let segment = &response.segments[0];
        assert_eq!(segment.text, "Hello");
        assert_eq!(segment.emotions, ["happy"]);
        assert!(segment.animations.is_empty());
        assert_eq!(segment.intents.len(), 6);
        assert_eq!(
            segment.intents[0].payload,
            Map::from_iter([("pose".into(), json!("ring"))])
        );
        assert_eq!(segment.intents[2].payload["x"], 0.35);
        assert_eq!(segment.intents[3].payload["opacity"], 0.15);
        assert_eq!(segment.intents[4].payload["strength"], 0.03);
        assert_eq!(segment.intents[5].payload["duration"], 0.5);
        assert_eq!(response.attitude_change, 0.0);
        assert!(response.memory_add.is_none());
    }
}
