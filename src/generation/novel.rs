use super::StructuredResponse;
use crate::{game_context::novel, turn::ResponseSegment};

pub(super) fn sanitize_response(response: StructuredResponse) -> StructuredResponse {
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
                    .filter(|emotion| novel::valid_emotion(emotion))
                    .collect(),
                intents: segment
                    .intents
                    .into_iter()
                    .filter_map(novel::sanitize_intent)
                    .collect(),
                ..ResponseSegment::default()
            })
            .collect(),
        ..StructuredResponse::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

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
