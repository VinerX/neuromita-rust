use super::*;
use crate::timeline::domain::{TimelineAssetRef, TimelineMessagePart, parse_message_content};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::digest::{Context, SHA256};

pub(super) type AssetCatalog = BTreeMap<String, TimelineAssetRef>;

const MAX_SINGLE_BINARY: usize = 16 * 1024 * 1024;
const MAX_TOTAL_BINARY: usize = 64 * 1024 * 1024;

pub(super) fn validate_assets(
    envelope: &PythonEnvelope,
) -> Result<AssetCatalog, PythonArchiveError> {
    let mut seen = HashMap::<&str, (&str, usize)>::new();
    let mut budget = 0_usize;
    for asset in &envelope.assets {
        let (major, minor) = asset
            .media_type
            .split_once('/')
            .ok_or(PythonArchiveError::Invalid("invalid asset MIME"))?;
        let starts_alphanumeric = |part: &str| {
            part.as_bytes()
                .first()
                .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        };
        if !starts_alphanumeric(major)
            || !starts_alphanumeric(minor)
            || asset.media_type == "image/jpg"
            || asset.media_type.len() > 127
            || !major.bytes().chain(minor.bytes()).all(|ch| {
                ch.is_ascii_lowercase() || ch.is_ascii_digit() || b"!#$&^_.+-".contains(&ch)
            })
        {
            return Err(PythonArchiveError::Invalid("invalid asset MIME"));
        }
        if !asset.asset_id.starts_with("sha256:")
            || asset.asset_id.len() != 71
            || !asset.asset_id[7..]
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(PythonArchiveError::Invalid("asset identity"));
        }
        let bytes = STANDARD
            .decode(&asset.base64)
            .map_err(|_| PythonArchiveError::Invalid("invalid asset base64"))?;
        if bytes.len() > MAX_SINGLE_BINARY {
            return Err(PythonArchiveError::Invalid("asset too large"));
        }
        budget = budget
            .checked_add(bytes.len())
            .filter(|size| *size <= MAX_TOTAL_BINARY)
            .ok_or(PythonArchiveError::Invalid("asset budget"))?;
        let mut content = Context::new(&SHA256);
        content.update(asset.media_type.as_bytes());
        content.update(&[0]);
        content.update(&bytes);
        let hex = content
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if asset.asset_id != format!("sha256:{hex}")
            || seen
                .insert(&asset.asset_id, (&asset.media_type, bytes.len()))
                .is_some()
        {
            return Err(PythonArchiveError::Invalid("invalid or duplicate binary"));
        }
    }
    let mut references = HashMap::new();
    fn visit<'a>(
        value: &'a Value,
        refs: &mut HashMap<&'a str, (&'a str, usize)>,
    ) -> Result<(), PythonArchiveError> {
        match value {
            Value::Object(map) => {
                if map.get("type").and_then(Value::as_str) == Some("image_ref") {
                    let id = map
                        .get("asset_id")
                        .and_then(Value::as_str)
                        .ok_or(PythonArchiveError::Invalid("asset reference"))?;
                    let mime = map
                        .get("media_type")
                        .and_then(Value::as_str)
                        .ok_or(PythonArchiveError::Invalid("asset reference"))?;
                    let size = map
                        .get("byte_size")
                        .and_then(Value::as_u64)
                        .and_then(|size| usize::try_from(size).ok())
                        .ok_or(PythonArchiveError::Invalid("asset reference"))?;
                    if let Some(previous) = refs.insert(id, (mime, size))
                        && previous != (mime, size)
                    {
                        return Err(PythonArchiveError::Invalid("conflicting reference"));
                    }
                }
                for item in map.values() {
                    visit(item, refs)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    visit(item, refs)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    for event in &envelope.events {
        visit(&event.payload, &mut references)?;
    }
    for (id, reference) in &references {
        if seen.get(id).copied() != Some(*reference) {
            return Err(PythonArchiveError::Invalid(
                "missing or mismatched referenced asset",
            ));
        }
    }
    if seen.len() != references.len() {
        return Err(PythonArchiveError::Invalid("unreferenced archive asset"));
    }
    Ok(seen
        .into_iter()
        .map(|(id, (mime, size))| {
            (
                id.to_owned(),
                TimelineAssetRef {
                    digest: id[7..].to_owned(),
                    size: size as u64,
                    media_type: mime.to_owned(),
                },
            )
        })
        .collect())
}

/// Python freeze_message writes ordered parts, often mirrored in semantic_message.
/// Convert each verified reference in place, keeping unrelated message metadata.
pub(super) fn convert_message_content(
    event: &mut serde_json::Map<String, Value>,
    assets: &AssetCatalog,
    revision: bool,
) -> Result<(), PythonArchiveError> {
    const DISPLAY_ROLES: &str = "python_image_display_roles";
    if event.contains_key(DISPLAY_ROLES) {
        return Err(PythonArchiveError::Invalid(
            "reserved Python image metadata",
        ));
    }
    let payload = if revision {
        event
            .get_mut("message")
            .and_then(Value::as_object_mut)
            .ok_or(PythonArchiveError::Invalid("missing revision message"))?
    } else {
        &mut *event
    };
    let mut roles = BTreeMap::new();
    let nested = payload
        .get_mut("message")
        .and_then(Value::as_object_mut)
        .and_then(|message| message.remove("content"));
    let has_nested_content = nested.is_some();
    let top_level = payload.contains_key("content") || payload.contains_key("attachments");
    let mut content = payload.remove("content");
    if let Some(other) = nested {
        if top_level && (content.as_ref() != Some(&other) || payload.contains_key("attachments")) {
            return Err(PythonArchiveError::Invalid(
                "conflicting Python message content",
            ));
        }
        content = Some(other);
    }
    if let Some(attachments) = payload.remove("attachments") {
        let list = attachments
            .as_array()
            .filter(|items| !items.is_empty() && items.len() <= 31)
            .ok_or(PythonArchiveError::Invalid("Python attachment count"))?;
        let mut parts = Vec::new();
        match content {
            Some(Value::String(text)) => parts.push(json!({"type":"text","text":text})),
            Some(_) => {
                return Err(PythonArchiveError::Invalid(
                    "Python attachment text is not a string",
                ));
            }
            None => {}
        }
        for item in list {
            parts.push(image_part(item, assets, parts.len(), &mut roles)?);
        }
        content = Some(Value::Array(parts));
    } else if let Some(value) = content.as_mut() {
        if is_image_ref(value) {
            *value = Value::Array(vec![image_part(value, assets, 0, &mut roles)?]);
        } else if let Some(parts) = value.as_array_mut() {
            for (index, part) in parts.iter_mut().enumerate() {
                if is_image_ref(part) {
                    *part = image_part(part, assets, index, &mut roles)?;
                } else if part.get("type").is_some_and(|kind| kind != "text") {
                    return Err(PythonArchiveError::Invalid(
                        "Python media requires typed native conversion",
                    ));
                }
            }
        }
    }
    if contains_python_media(&Value::Object(payload.clone())) {
        return Err(PythonArchiveError::Invalid(
            "Python media requires typed native conversion",
        ));
    }
    if let Some(content) = content {
        parse_message_content(&content).map_err(|_| {
            PythonArchiveError::Invalid("Python message content is not representable")
        })?;
        if has_nested_content {
            payload["message"]["content"] = content.clone();
        }
        if top_level {
            payload.insert("content".into(), content);
        }
    }
    // A display role belongs to one occurrence, never the blob or the author.
    // Keep it on this immutable event, outside the mutable message projection.
    if !roles.is_empty() {
        event.insert(DISPLAY_ROLES.into(), json!(roles));
    }
    Ok(())
}

fn is_image_ref(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("image_ref")
}

fn image_part(
    value: &Value,
    assets: &AssetCatalog,
    index: usize,
    roles: &mut BTreeMap<usize, String>,
) -> Result<Value, PythonArchiveError> {
    let role = value.get("display_role");
    if !is_image_ref(value)
        || value.as_object().map(|map| map.len()) != Some(4 + usize::from(role.is_some()))
    {
        return Err(PythonArchiveError::Invalid("Python attachment shape"));
    }
    if let Some(role) = role {
        let role = role
            .as_str()
            .ok_or(PythonArchiveError::Invalid("Python image display role"))?;
        roles.insert(index, role.to_owned());
    }
    // Inspection checked every occurrence against the same immutable binary closure.
    let asset = value["asset_id"]
        .as_str()
        .and_then(|id| assets.get(id))
        .filter(|reference| reference.media_type.starts_with("image/"))
        .ok_or(PythonArchiveError::Invalid("Python attachment mismatch"))?;
    serde_json::to_value(TimelineMessagePart::Image {
        asset: asset.clone(),
    })
    .map_err(|_| PythonArchiveError::Encoding)
}

pub(super) fn contains_python_media(value: &Value) -> bool {
    match value {
        Value::Object(map) => is_image_ref(value) || map.values().any(contains_python_media),
        Value::Array(values) => values.iter().any(contains_python_media),
        _ => false,
    }
}
