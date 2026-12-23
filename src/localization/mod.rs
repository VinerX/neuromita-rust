mod catalog;
mod error;
#[path = "../../localization/id.rs"]
mod id;
mod message;

pub use catalog::{FallbackPolicy, LanguageInfo, LocaleId, Localizer};
pub use error::LocalizationError;
pub use message::{Argument, LocalizedText, i18n};

impl Localizer {
    pub fn bundled(fallback: FallbackPolicy) -> Result<Self, LocalizationError> {
        let sources = serde_json::from_str(include_str!(concat!(
            env!("OUT_DIR"),
            "/localization-messages.json"
        )))
        .map_err(|e| LocalizationError::Catalog(e.to_string()))?;
        Self::from_compiled(
            sources,
            include_bytes!(concat!(env!("OUT_DIR"), "/localization-catalogs.json")),
            fallback,
        )
    }
}

/// Exports the declarations extracted from code, including untranslated ID entries.
pub fn source_template_json() -> Result<String, LocalizationError> {
    let sources: std::collections::BTreeMap<String, String> = serde_json::from_str(include_str!(
        concat!(env!("OUT_DIR"), "/localization-messages.json")
    ))
    .map_err(|e| LocalizationError::Catalog(e.to_string()))?;
    let entries = sources
        .into_iter()
        .map(|(id, source)| (id, serde_json::json!({"source": source, "translation": ""})))
        .collect::<std::collections::BTreeMap<_, _>>();
    serde_json::to_string_pretty(&entries).map_err(|e| LocalizationError::Catalog(e.to_string()))
}
