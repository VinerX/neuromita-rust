//! OpenRouter-specific request policy. UI flags never enter the provider object.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

use super::PresetCatalogError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSort {
    Price,
    Latency,
    Throughput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataCollection {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MaxPrice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OpenRouterRouting {
    pub enabled: bool,
    pub tail_system_to_user: bool,
    pub order: Vec<String>,
    pub only: Vec<String>,
    pub ignore: Vec<String>,
    pub quantizations: Vec<String>,
    pub sort: Option<ProviderSort>,
    pub data_collection: Option<DataCollection>,
    pub allow_fallbacks: bool,
    pub require_parameters: bool,
    pub zdr: bool,
    pub max_price: MaxPrice,
}
impl Default for OpenRouterRouting {
    fn default() -> Self {
        Self {
            enabled: false,
            tail_system_to_user: true,
            order: Vec::new(),
            only: Vec::new(),
            ignore: Vec::new(),
            quantizations: Vec::new(),
            sort: None,
            data_collection: None,
            allow_fallbacks: false,
            require_parameters: false,
            zdr: false,
            max_price: MaxPrice::default(),
        }
    }
}

impl OpenRouterRouting {
    /// Match the PyQt comma/newline list editor, retaining first occurrence order.
    pub fn parse_list(text: &str) -> Vec<String> {
        let mut seen = BTreeSet::new();
        text.split([',', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty() && seen.insert(*s))
            .map(str::to_owned)
            .collect()
    }

    pub fn parse_price(text: &str) -> Result<Option<f64>, PresetCatalogError> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        text.replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(Some)
            .ok_or_else(|| PresetCatalogError::Invalid("invalid OpenRouter price limit".into()))
    }

    pub fn validate(&self) -> Result<(), PresetCatalogError> {
        for list in [&self.order, &self.only, &self.ignore, &self.quantizations] {
            let mut seen = BTreeSet::new();
            if list.iter().any(|item| {
                item.is_empty()
                    || item.trim() != item
                    || item.chars().any(char::is_control)
                    || !seen.insert(item)
            }) {
                return Err(PresetCatalogError::Invalid(
                    "invalid OpenRouter routing list".into(),
                ));
            }
        }
        let p = &self.max_price;
        if [p.prompt, p.completion, p.request, p.image, p.audio, p.total]
            .into_iter()
            .flatten()
            .any(|v| !v.is_finite() || v < 0.0)
        {
            return Err(PresetCatalogError::Invalid(
                "invalid OpenRouter price limit".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn provider_object(&self) -> Option<Value> {
        if !self.enabled {
            return None;
        }
        let mut out = json!({
            "allow_fallbacks": self.allow_fallbacks,
            "require_parameters": self.require_parameters,
            "zdr": self.zdr,
        });
        for (key, list) in [
            ("order", &self.order),
            ("only", &self.only),
            ("ignore", &self.ignore),
            ("quantizations", &self.quantizations),
        ] {
            if !list.is_empty() {
                out[key] = json!(list);
            }
        }
        if let Some(sort) = self.sort {
            out["sort"] = json!(sort);
        }
        if let Some(data) = self.data_collection {
            out["data_collection"] = json!(data);
        }
        if self.max_price != MaxPrice::default() {
            out["max_price"] = json!(self.max_price);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_routing_does_not_send_ui_flags_or_empty_values() {
        let mut r = OpenRouterRouting {
            order: OpenRouterRouting::parse_list("together, fireworks\ngroq, together, "),
            sort: Some(ProviderSort::Price),
            data_collection: Some(DataCollection::Deny),
            max_price: MaxPrice {
                prompt: OpenRouterRouting::parse_price("0,05").unwrap(),
                completion: Some(0.0),
                ..Default::default()
            },
            zdr: true,
            ..Default::default()
        };
        assert_eq!(r.provider_object(), None);
        r.enabled = true;
        assert_eq!(
            r.provider_object(),
            Some(
                json!({"order":["together","fireworks","groq"],"allow_fallbacks":false,"require_parameters":false,"zdr":true,"sort":"price","data_collection":"deny","max_price":{"prompt":0.05,"completion":0.0}})
            )
        );
        let restored: OpenRouterRouting =
            serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        assert_eq!(restored, r);
        assert!(r.validate().is_ok());
        for invalid in ["NaN", "-1", "inf", "1,2,3"] {
            assert!(OpenRouterRouting::parse_price(invalid).is_err());
        }
        r.max_price.total = Some(-1.0);
        assert!(r.validate().is_err());
    }
}
