use super::*;
use crate::generation::{MAX_FALLBACKS, MAX_RESERVE_KEYS, MessageTransformKind};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Policy {
    pub reserves: Vec<SecretKey>,
    pub distribute: bool,
    pub tools_native: Option<bool>,
    pub targets: Vec<u32>,
}

#[derive(Default)]
pub(super) struct Extensions {
    pub removed_positions: usize,
    pub skip_reasons: BTreeMap<u32, &'static str>,
    pub policies: BTreeMap<u32, Policy>,
    pub notes: BTreeMap<u32, Vec<&'static str>>,
}

impl Extensions {
    pub fn extract(&mut self, source: &mut Value) {
        let Some(records) = source.get_mut("presets").and_then(Value::as_object_mut) else {
            return;
        };
        for (key, value) in records {
            let Ok(id) = key.parse::<u32>() else { continue };
            if id.to_string() != *key {
                continue;
            }
            let Some(r) = value.as_object_mut() else {
                continue;
            };
            let mut policy = Policy::default();
            let notes = self.notes.entry(id).or_default();
            if let Some(keys) = r.get("reserve_keys").and_then(Value::as_array)
                && keys.len() <= MAX_RESERVE_KEYS
                && keys.iter().all(|v| {
                    v.as_str().is_some_and(|s| {
                        !s.is_empty()
                            && s.len() <= 16384
                            && !s.chars().any(|c| c.is_control() || c.is_whitespace())
                    })
                })
            {
                for s in keys.iter().filter_map(Value::as_str) {
                    let key = SecretKey::new(s.to_owned());
                    if !policy.reserves.contains(&key) {
                        policy.reserves.push(key);
                    }
                }
                r.remove("reserve_keys");
            }
            if let Some(flag) = r.get("reserve_keys_distribute").and_then(Value::as_bool) {
                policy.distribute = flag;
                r.remove("reserve_keys_distribute");
            }
            if let Some(routes) = r.get("fallbacks").and_then(Value::as_array)
                && routes.len() <= MAX_FALLBACKS
            {
                for route in routes {
                    if let Some(target) = route.get("preset_id").and_then(number)
                        && target != id
                        && !policy.targets.contains(&target)
                        && route
                            .get("model")
                            .is_none_or(|m| m.is_null() || m.as_str() == Some(""))
                    {
                        policy.targets.push(target);
                    } else {
                        notes.push("fallback_model_or_route");
                    }
                }
                r.remove("fallbacks");
            }
            if r.get("known_models").is_some_and(Value::is_array) {
                if r.get("known_models")
                    .and_then(Value::as_array)
                    .is_some_and(|v| !v.is_empty())
                {
                    notes.push("known_models");
                }
                r.remove("known_models");
            }
            if r.get("test_url").is_some_and(Value::is_string) {
                if r["test_url"] != "" {
                    notes.push("test_url");
                }
                r.remove("test_url");
            }
            if let Some(settings) = r.get_mut("model_settings").and_then(Value::as_object_mut) {
                if settings
                    .get("enabled")
                    .and_then(Value::as_array)
                    .is_some_and(|v| v.iter().any(|k| k == "reasoning_effort"))
                    && let Some(support) = settings
                        .get_mut("support_overrides")
                        .and_then(Value::as_object_mut)
                    && let Some(flag) = support.get("tools_native").and_then(Value::as_bool)
                {
                    policy.tools_native = Some(flag);
                    support.remove("tools_native");
                }
                if settings
                    .get("sparse_response")
                    .is_some_and(Value::is_boolean)
                {
                    notes.push("sparse_response");
                    settings.remove("sparse_response");
                }
            }
            if let Some(transforms) = r
                .get_mut("protocol_overrides")
                .and_then(|v| v.get_mut("transforms"))
                .and_then(Value::as_array_mut)
            {
                for t in transforms {
                    if t.as_object().is_some_and(|o| o.len() == 1)
                        && let Some(kind) = MessageTransformKind::EDITOR
                            .iter()
                            .find(|k| t.get("id").and_then(Value::as_str) == Some(k.id()))
                        && let Ok(default) = serde_json::to_value(kind.instantiate())
                    {
                        *t = default;
                    }
                }
            }
            self.policies.insert(id, policy);
        }
        self.notes.retain(|_, v| !v.is_empty());
    }
}
