//! Shared conversion for interactive review and strict offline staging.
use super::{ImportedTemplate, PythonPresetImport};
use crate::{
    generation::{PresetId, StoredPresets},
    import_json::{InvalidInput, parse_unique_json},
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonPresetStagePreview {
    pub converted_ids: Vec<u32>,
    pub blocked_ids: Vec<u32>,
    pub blocked_without_id: usize,
    /// Unsupported semantic field names only; never expose source values or keys.
    pub unsupported_fields_by_id: BTreeMap<u32, Vec<String>>,
    pub template_count: usize,
    pub preserved_ids: Vec<u32>,
    pub python_order_imported: bool,
}

impl PythonPresetStagePreview {
    pub fn blocked_count(&self) -> usize {
        self.blocked_ids.len() + self.blocked_without_id
    }
}

pub(crate) struct ConvertedCatalog {
    pub catalog: StoredPresets,
    pub credentials: BTreeMap<String, String>,
    pub templates: Vec<ImportedTemplate>,
}

pub(crate) struct CatalogPlan {
    pub preview: PythonPresetStagePreview,
    pub converted: Option<ConvertedCatalog>,
}

impl CatalogPlan {
    /// Explicit live-review policy for Python's dictionary layout. Never repair
    /// record identities or change the strict offline staging contract.
    pub(crate) fn clean_display_order(source: &mut Value) -> usize {
        let Some(root) = source.as_object_mut() else {
            return 0;
        };
        let Some(ids) = root
            .get("presets")
            .and_then(Value::as_object)
            .map(|records| records.keys().cloned().collect::<BTreeSet<_>>())
        else {
            return 0;
        };
        let Some(order) = root.get_mut("order").and_then(Value::as_array_mut) else {
            return 0;
        };
        let before = order.len();
        let mut seen = BTreeSet::new();
        order.retain(|entry| {
            user_id(entry).is_some_and(|id| ids.contains(&id.to_string()) && seen.insert(id))
        });
        before - order.len()
    }

    /// Live import may omit explicitly reported unsupported records. Offline
    /// staging remains all-or-nothing. Revalidate the subset through the same parser.
    pub(crate) fn compatible(
        presets: &[u8],
        templates: &[u8],
    ) -> Result<(Self, usize), InvalidInput> {
        let mut source = normalize_python_preset_source(&parse_unique_json(presets)?)?;
        // Python writes the dormant OpenRouter form for unrelated protocols too.
        // Leave active routing and non-default tail handling for strict validation.
        if let Some(records) = source.get_mut("presets").and_then(Value::as_object_mut) {
            for record in records.values_mut().filter_map(Value::as_object_mut) {
                if let Some(routing) = record.get("openrouter_routing")
                    && routing.get("enabled") == Some(&Value::Bool(false))
                    && routing
                        .get("tail_system_to_user")
                        .is_none_or(|v| v == &Value::Bool(true))
                {
                    record.remove("openrouter_routing");
                }
            }
        }
        let bytes = serde_json::to_vec(&source)
            .map_err(|_| InvalidInput("Invalid preset source".into()))?;
        let stage = Self::prepare(&bytes, templates)?;
        let blocked = stage.preview.blocked_count();
        if blocked == 0 || stage.preview.converted_ids.is_empty() {
            return Ok((stage, blocked));
        }
        let allowed: BTreeSet<_> = stage.preview.converted_ids.into_iter().collect();
        let invalid = || InvalidInput("Unsupported preset subset".into());
        source["presets"]
            .as_object_mut()
            .ok_or_else(invalid)?
            .retain(|key, _| key.parse::<u32>().is_ok_and(|id| allowed.contains(&id)));
        if let Some(order) = source.get_mut("order").and_then(Value::as_array_mut) {
            order.retain(|entry| user_id(entry).is_some_and(|id| allowed.contains(&id)));
        }
        let subset = Self::prepare(
            &serde_json::to_vec(&source).map_err(|_| invalid())?,
            templates,
        )?;
        if subset.preview.blocked_count() != 0 {
            return Err(invalid());
        }
        let mut subset = subset;
        subset.preview.blocked_ids = stage.preview.blocked_ids;
        subset.preview.blocked_without_id = stage.preview.blocked_without_id;
        Ok((subset, blocked))
    }

    pub(crate) fn prepare(presets: &[u8], templates: &[u8]) -> Result<Self, InvalidInput> {
        if presets.len() > MAX_SOURCE_BYTES || templates.len() > MAX_SOURCE_BYTES {
            return Err(InvalidInput("source JSON exceeds 8 MiB".into()));
        }
        let source_json = parse_unique_json(presets)?;
        let preset_json = normalize_python_preset_source(&source_json)?;
        let template_json = parse_unique_json(templates)?;
        let sources = preset_json
            .get("presets")
            .and_then(Value::as_object)
            .ok_or_else(|| InvalidInput("expected current Python presets object".into()))?;
        let template_ids = template_json
            .get("templates")
            .and_then(Value::as_object)
            .ok_or_else(|| InvalidInput("expected current Python templates object".into()))?;
        if sources.is_empty() {
            return Err(InvalidInput("no Python presets to import".into()));
        }
        let normalized_presets = serde_json::to_vec(&preset_json)
            .map_err(|_| InvalidInput("cannot encode Python presets".into()))?;
        let plan = PythonPresetImport::parse(&normalized_presets, templates)
            .map_err(|_| InvalidInput("cannot parse Python preset format".into()))?;
        let mut blocked_ids = Vec::new();
        let mut blocked_without_id = 0;
        let mut unsupported_fields_by_id = BTreeMap::<u32, Vec<String>>::new();
        let mut valid_ids = Vec::new();
        let mut occurrences = BTreeMap::<u32, usize>::new();
        let template_numeric_ids: BTreeSet<u32> = template_ids
            .keys()
            .filter_map(|value| value.parse::<u32>().ok())
            .collect();
        for source_id in sources.keys() {
            if let Ok(id) = source_id.parse::<u32>() {
                *occurrences.entry(id).or_default() += 1;
            }
        }
        for (source_id, source_record) in sources {
            let id = source_id.parse::<u32>().ok().filter(|id| *id > 0);
            let unsupported = unrepresented_preset_fields(source_record);
            if let Some(id) = id
                && !unsupported.is_empty()
            {
                unsupported_fields_by_id
                    .entry(id)
                    .or_default()
                    .extend(unsupported.iter().map(|field| (*field).into()));
            }
            if id.is_none()
                || id.is_some_and(|id| template_numeric_ids.contains(&id))
                || id.is_some_and(|id| occurrences.get(&id).copied().unwrap_or(0) != 1)
                || source_record
                    .get("id")
                    .is_some_and(|inner| user_id(inner) != id)
                || !unsupported.is_empty()
                || plan
                    .blockers
                    .iter()
                    .any(|blocker| blocker.source_id == *source_id)
                || !id.is_some_and(|id| plan.records.contains_key(&crate::generation::PresetId(id)))
            {
                if let Some(id) = id {
                    blocked_ids.push(id);
                } else {
                    blocked_without_id += 1;
                }
            } else if let Some(id) = id {
                valid_ids.push(id);
            }
        }
        valid_ids.sort_unstable();
        blocked_ids.sort_unstable();
        let preview = PythonPresetStagePreview {
            converted_ids: valid_ids.clone(),
            blocked_ids,
            blocked_without_id,
            unsupported_fields_by_id,
            template_count: template_ids.len(),
            preserved_ids: Vec::new(),
            python_order_imported: source_json.get("order").is_some()
                || source_json.get("custom_order").is_some(),
        };
        let converted = if preview.blocked_count() == 0 {
            let order = normalized_python_order(&preset_json, &valid_ids)?;
            let catalog = StoredPresets::from_records(plan.records)
                .map_err(|_| InvalidInput("invalid converted preset catalog".into()))?
                .with_order(&order.into_iter().map(PresetId).collect::<Vec<_>>())
                .map_err(|_| InvalidInput("invalid Python preset order".into()))?;
            Some(ConvertedCatalog {
                catalog,
                credentials: plan.credentials,
                templates: plan.templates,
            })
        } else {
            None
        };
        Ok(Self { preview, converted })
    }
}

fn unrepresented_preset_fields(preset: &Value) -> Vec<&'static str> {
    let mut fields = Vec::new();
    for (name, field) in [
        ("openrouter_routing", "openrouter_routing"),
        ("model_profiles", "model_profiles"),
        ("known_models", "known_models"),
    ] {
        if preset.get(name).is_some_and(has_nonempty_value) {
            fields.push(field);
        }
    }
    if preset
        .get("reserve_keys_distribute")
        .is_some_and(|value| value != &Value::Bool(false) && !value.is_null())
    {
        fields.push("reserve_keys_distribute");
    }
    if preset.get("test_url").is_some_and(has_nonempty_value) {
        fields.push("test_url");
    }
    if preset
        .get("preferred_model")
        .is_some_and(|value| match value {
            Value::Null => false,
            Value::String(preferred) => {
                !preferred.is_empty()
                    && preset.get("default_model").and_then(Value::as_str) != Some(preferred)
            }
            _ => true,
        })
    {
        fields.push("preferred_model");
    }
    let Some(settings) = preset.get("model_settings") else {
        fields.push("model_settings");
        return fields;
    };
    if !settings.is_object() {
        fields.push("model_settings");
        return fields;
    }
    if settings
        .get("schema_override")
        .is_some_and(|value| !value.is_null() && !value.as_object().is_some_and(|m| m.is_empty()))
    {
        fields.push("model_settings.schema_override");
    }
    if settings
        .get("sparse_response")
        .is_some_and(|value| !value.is_null())
    {
        fields.push("model_settings.sparse_response");
    }
    if let Some(support) = settings.get("support_overrides") {
        match support.as_object() {
            Some(values) if values.keys().any(|key| key != "structured_output") => {
                fields.push("model_settings.support_overrides");
            }
            None if !support.is_null() => fields.push("model_settings.support_overrides"),
            _ => {}
        }
    }
    if let Some(enabled) = settings.get("enabled").and_then(Value::as_array) {
        let mut unique = BTreeSet::new();
        if enabled
            .iter()
            .filter_map(Value::as_str)
            .any(|field| !unique.insert(field))
        {
            fields.push("model_settings.enabled");
        }
    }
    fields
}

fn has_nonempty_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
        _ => true,
    }
}

pub(crate) fn user_id(value: &Value) -> Option<u32> {
    let number = match value {
        Value::Number(number) => number.as_u64()?,
        Value::String(value) => value.trim().parse::<u64>().ok()?,
        _ => return None,
    };
    u32::try_from(number).ok().filter(|id| *id > 0)
}

pub(crate) fn normalize_python_preset_source(source: &Value) -> Result<Value, InvalidInput> {
    let invalid = || InvalidInput("invalid historical Python preset layout".into());
    let (records, order, derive_sequence_order) = match source {
        Value::Object(root) if root.contains_key("presets") => {
            if root.contains_key("custom") || root.contains_key("custom_order") {
                return Err(invalid());
            }
            match root.get("presets") {
                Some(Value::Object(_)) => return Ok(source.clone()),
                Some(Value::Array(records)) => (records.clone(), root.get("order").cloned(), true),
                _ => return Err(invalid()),
            }
        }
        Value::Object(root) if root.contains_key("custom") => {
            if root.contains_key("order") {
                return Err(invalid());
            }
            let records = root
                .get("custom")
                .and_then(Value::as_object)
                .ok_or_else(invalid)?
                .values()
                .cloned()
                .collect::<Vec<_>>();
            let order = root.get("custom_order").cloned();
            if records.len() > 1 && order.as_ref().is_none_or(Value::is_null) {
                return Err(InvalidInput(
                    "historical custom_order is required to preserve multiple preset positions"
                        .into(),
                ));
            }
            (records, order, false)
        }
        Value::Array(records) => (records.clone(), None, true),
        _ => return Err(invalid()),
    };
    let mut mapped = Map::new();
    let mut list_order = Vec::with_capacity(records.len());
    for record in records {
        let id = record
            .as_object()
            .and_then(|entry| entry.get("id"))
            .and_then(user_id)
            .ok_or_else(invalid)?;
        list_order.push(Value::from(id));
        if mapped.insert(id.to_string(), record).is_some() {
            return Err(InvalidInput("duplicate Python user preset ID".into()));
        }
    }
    let mut canonical = Map::new();
    canonical.insert("presets".into(), Value::Object(mapped));
    match order {
        Some(order) if !order.is_null() => {
            canonical.insert("order".into(), order);
        }
        _ if derive_sequence_order => {
            canonical.insert("order".into(), Value::Array(list_order));
        }
        _ => {}
    }
    Ok(Value::Object(canonical))
}

pub(crate) fn normalized_python_order(
    source: &Value,
    converted_ids: &[u32],
) -> Result<Vec<u32>, InvalidInput> {
    let user_ids: BTreeSet<u32> = converted_ids.iter().copied().collect();
    let mut result = Vec::with_capacity(user_ids.len());
    let mut seen = BTreeSet::new();
    if let Some(raw) = source.get("order").filter(|value| !value.is_null()) {
        let values = raw
            .as_array()
            .ok_or_else(|| InvalidInput("Python preset order must be a list".into()))?;
        for value in values {
            let id = user_id(value)
                .ok_or_else(|| InvalidInput("Python preset order has invalid ID".into()))?;
            if !user_ids.contains(&id) || !seen.insert(id) {
                return Err(InvalidInput(
                    "Python preset order references an unknown or duplicate user ID".into(),
                ));
            }
            result.push(id);
        }
    }
    result.extend(user_ids.into_iter().filter(|id| !seen.contains(id)));
    Ok(result)
}
