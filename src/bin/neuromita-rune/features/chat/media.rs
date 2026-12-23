//! Canonical image-part identity shared by row projection and viewport decoding.
use neuromita::timeline::{
    EventId,
    domain::{ProjectedMessage, TimelineAssetRef, TimelineMessagePart, parse_message_content},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::desktop) struct ThumbnailKey {
    pub event: EventId,
    pub part: usize,
    pub asset: TimelineAssetRef,
}

impl ThumbnailKey {
    pub fn matches(&self, message: Option<&ProjectedMessage>) -> bool {
        message
            .filter(|m| m.event_id == self.event)
            .and_then(|m| image_reference(m, self.part))
            .as_ref()
            == Some(&self.asset)
    }
}

pub(in crate::desktop) fn image_reference(
    message: &ProjectedMessage,
    part: usize,
) -> Option<TimelineAssetRef> {
    match parse_message_content(message.fields.get("content")?)
        .ok()?
        .into_iter()
        .nth(part)?
    {
        TimelineMessagePart::Image { asset } => Some(asset),
        _ => None,
    }
}

pub(in crate::desktop) fn image_keys(message: &ProjectedMessage) -> Vec<ThumbnailKey> {
    message
        .fields
        .get("content")
        .and_then(|v| parse_message_content(v).ok())
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .filter_map(|(part, value)| match value {
            TimelineMessagePart::Image { asset } => Some(ThumbnailKey {
                event: message.event_id,
                part,
                asset,
            }),
            _ => None,
        })
        .collect()
}
