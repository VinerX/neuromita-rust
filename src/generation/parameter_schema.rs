//! Preset-owned parameter declarations and values. Transport fields are never schema-owned.
use super::PresetCatalogError;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_SCHEMA_BYTES: usize = 1024 * 1024;
fn invalid(reason: impl Into<String>) -> PresetCatalogError {
    PresetCatalogError::Invalid(reason.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dialect {
    OpenaiChatCompletions,
    OpenaiResponses,
    GeminiGenerateContent,
}
impl Dialect {
    pub fn from_protocol(protocol: super::PresetProtocol) -> Self {
        match protocol {
            super::PresetProtocol::Gemini => Self::GeminiGenerateContent,
            super::PresetProtocol::OpenAi(super::openai::OpenAiProtocol::Responses) => {
                Self::OpenaiResponses
            }
            super::PresetProtocol::OpenAi(_) => Self::OpenaiChatCompletions,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Localized {
    Plain(String),
    Translations(BTreeMap<String, String>),
}
impl Default for Localized {
    fn default() -> Self {
        Self::Plain(String::new())
    }
}
impl Localized {
    pub fn text(&self, language: &str) -> &str {
        match self {
            Self::Plain(s) => s,
            Self::Translations(m) => m
                .get(language)
                .or_else(|| m.get("en"))
                .or_else(|| m.get("ru"))
                .map(String::as_str)
                .unwrap_or_default(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Number,
    Integer,
    Boolean,
    String,
    Array,
    Object,
}
impl Kind {
    fn numeric(self) -> bool {
        matches!(self, Self::Number | Self::Integer)
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: String,
    pub path: Vec<String>,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub default: Value,
    #[serde(default)]
    pub title: Localized,
    #[serde(default)]
    pub description: Localized,
    #[serde(default)]
    pub enabled_by_default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximum: Option<f64>,
    #[serde(default, rename = "enum", skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub special_values: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclusive_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<usize>,
}
fn equivalent(a: &Value, b: &Value) -> bool {
    a == b || a.as_f64().zip(b.as_f64()).is_some_and(|(x, y)| x == y)
}
impl Field {
    pub fn display(&self, value: &Value) -> String {
        value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string())
    }
    pub fn parse_text(&self, text: &str) -> Value {
        match self.kind {
            Kind::String => json!(text),
            _ => serde_json::from_str(text).unwrap_or_else(|_| json!(text)),
        }
    }
    fn parse(&self, value: &Value, check_enum: bool) -> Result<Value, PresetCatalogError> {
        let error = || invalid(format!("invalid parameter {}", self.id));
        let parsed = match self.kind {
            Kind::Number => {
                let n = value
                    .as_f64()
                    .or_else(|| value.as_str()?.trim().parse().ok())
                    .filter(|n| n.is_finite())
                    .ok_or_else(error)?;
                json!(n)
            }
            Kind::Integer => {
                if value.is_i64() || value.is_u64() {
                    value.clone()
                } else if let Some(s) = value.as_str() {
                    let s = s.trim();
                    if let Ok(n) = s.parse::<i64>() {
                        json!(n)
                    } else {
                        json!(s.parse::<u64>().map_err(|_| error())?)
                    }
                } else {
                    return Err(error());
                }
            }
            Kind::Boolean if value.is_boolean() => value.clone(),
            Kind::String if value.as_str().is_some_and(|s| !s.trim().is_empty()) => value.clone(),
            Kind::Array if value.is_array() => value.clone(),
            Kind::Object if value.is_object() => value.clone(),
            _ => return Err(error()),
        };
        if check_enum
            && self
                .choices
                .as_ref()
                .is_some_and(|list| !list.iter().any(|v| equivalent(v, &parsed)))
        {
            return Err(error());
        }
        if let Some(n) = parsed.as_f64()
            && !self.special_values.contains(&n)
            && (self.minimum.is_some_and(|min| n < min) || self.maximum.is_some_and(|max| n > max))
        {
            return Err(error());
        }
        if let Some(n) = parsed
            .as_str()
            .map(|s| s.chars().count())
            .or_else(|| parsed.as_array().map(Vec::len))
            && (self.min_length.is_some_and(|min| n < min)
                || self.max_length.is_some_and(|max| n > max))
        {
            return Err(error());
        }
        Ok(parsed)
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Supports {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools_native: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schema {
    pub schema_version: u32,
    pub id: String,
    pub revision: u32,
    pub dialect: Dialect,
    #[serde(default)]
    pub title: Localized,
    #[serde(default)]
    pub description: Localized,
    #[serde(default)]
    pub documentation_url: String,
    #[serde(default)]
    pub supports: Supports,
    pub fields: Vec<Field>,
}
fn identifier(s: &str, underscore: bool) -> bool {
    let mut bytes = s.bytes();
    s.len() <= 128
        && bytes.next().is_some_and(|b| {
            b.is_ascii_alphabetic()
                || (underscore && b == b'_')
                || (!underscore && b.is_ascii_digit())
        })
        && bytes.all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
fn protected(path: &[String], dialect: Dialect) -> bool {
    let root = path[0].as_str();
    if matches!(
        root,
        "model"
            | "messages"
            | "input"
            | "instructions"
            | "contents"
            | "systemInstruction"
            | "tools"
            | "tool_choice"
            | "toolConfig"
            | "parallel_tool_calls"
            | "stream"
            | "stream_options"
            | "response_format"
            | "provider"
            | "session_id"
            | "api_key"
            | "headers"
            | "options"
            | "previous_response_id"
            | "background"
            | "conversation"
            | "n"
    ) {
        return true;
    }
    if dialect == Dialect::GeminiGenerateContent {
        root != "generationConfig"
            || path.len() < 2
            || matches!(
                path[1].as_str(),
                "responseMimeType" | "responseSchema" | "responseJsonSchema" | "candidateCount"
            )
    } else {
        root == "generationConfig" || (root == "text" && (path.len() == 1 || path[1] == "format"))
    }
}
impl Schema {
    pub fn read(bytes: &[u8], dialect: Dialect) -> Result<Self, PresetCatalogError> {
        if bytes.len() > MAX_SCHEMA_BYTES {
            return Err(invalid("parameter schema is too large"));
        }
        let schema: Self =
            serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
                .map_err(|e| invalid(e.to_string()))?;
        schema.validate(dialect)?;
        Ok(schema)
    }
    pub fn validate(&self, dialect: Dialect) -> Result<(), PresetCatalogError> {
        if self.schema_version != 1
            || self.revision == 0
            || !identifier(&self.id, false)
            || self.dialect != dialect
            || self.fields.len() > 128
        {
            return Err(invalid("invalid schema identity, version or dialect"));
        }
        let mut ids = BTreeSet::new();
        let mut paths: Vec<&[String]> = Vec::new();
        let mut groups = BTreeSet::new();
        for f in &self.fields {
            if !identifier(&f.id, true)
                || !ids.insert(&f.id)
                || f.path.is_empty()
                || f.path.len() > 12
                || f.path.iter().any(|p| {
                    p.trim() != p
                        || p.is_empty()
                        || p.len() > 128
                        || p.chars().any(char::is_control)
                })
                || protected(&f.path, dialect)
                || paths
                    .iter()
                    .any(|p| p.starts_with(&f.path) || f.path.starts_with(p))
            {
                return Err(invalid(format!(
                    "invalid or protected parameter path: {}",
                    f.id
                )));
            }
            paths.push(&f.path);
            if (!f.kind.numeric()
                && (f.minimum.is_some() || f.maximum.is_some() || !f.special_values.is_empty()))
                || (!matches!(f.kind, Kind::String | Kind::Array)
                    && (f.min_length.is_some() || f.max_length.is_some()))
                || f.minimum.zip(f.maximum).is_some_and(|(a, b)| a > b)
                || f.min_length.zip(f.max_length).is_some_and(|(a, b)| a > b)
                || [f.minimum, f.maximum]
                    .into_iter()
                    .flatten()
                    .chain(f.special_values.iter().copied())
                    .any(|n| !n.is_finite())
            {
                return Err(invalid(format!("invalid bounds: {}", f.id)));
            }
            if let Some(g) = &f.exclusive_group
                && (g.is_empty() || (f.enabled_by_default && !groups.insert(g)))
            {
                return Err(invalid("conflicting schema defaults"));
            }
            if let Some(list) = &f.choices {
                if list.is_empty() {
                    return Err(invalid("empty parameter enum"));
                }
                for v in list {
                    f.parse(v, false)?;
                }
            }
            f.parse(&f.default, true)?;
        }
        Ok(())
    }
}

/// The exact schema and disabled values belong to the preset, not a mutable global registry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub schema: Schema,
    pub values: BTreeMap<String, Value>,
    pub enabled: BTreeSet<String>,
    #[serde(default)]
    pub support_overrides: Supports,
}
impl Document {
    pub fn new(schema: Schema) -> Self {
        Self {
            values: schema
                .fields
                .iter()
                .map(|f| (f.id.clone(), f.default.clone()))
                .collect(),
            enabled: schema
                .fields
                .iter()
                .filter(|f| f.enabled_by_default)
                .map(|f| f.id.clone())
                .collect(),
            schema,
            support_overrides: Default::default(),
        }
    }
    pub fn change_schema(&mut self, schema: Schema) {
        let mut next = Self::new(schema);
        for (id, value) in &mut next.values {
            if let Some(old) = self.values.get(id) {
                *value = old.clone();
            }
        }
        next.enabled.clear();
        next.enabled.extend(
            self.enabled
                .iter()
                .filter(|id| next.values.contains_key(*id))
                .cloned(),
        );
        next.support_overrides = self.support_overrides.clone();
        *self = next;
    }
    pub fn value<'a>(&'a self, field: &'a Field) -> &'a Value {
        self.values.get(&field.id).unwrap_or(&field.default)
    }
    pub fn structured(&self) -> bool {
        self.support_overrides
            .structured_output
            .or(self.schema.supports.structured_output)
            .unwrap_or(true)
    }
    pub fn native_tools(&self) -> bool {
        self.support_overrides
            .tools_native
            .or(self.schema.supports.tools_native)
            .unwrap_or(true)
    }
    pub fn streaming(&self) -> bool {
        self.support_overrides
            .streaming
            .or(self.schema.supports.streaming)
            .unwrap_or(true)
    }
    pub fn compile(&self, dialect: Dialect) -> Result<Value, PresetCatalogError> {
        self.schema.validate(dialect)?;
        if self
            .enabled
            .iter()
            .any(|id| !self.schema.fields.iter().any(|f| &f.id == id))
            || self
                .values
                .keys()
                .any(|id| !self.schema.fields.iter().any(|f| &f.id == id))
        {
            return Err(invalid("unknown parameter id"));
        }
        let mut out = Map::new();
        let mut groups = BTreeSet::new();
        for f in &self.schema.fields {
            if !self.enabled.contains(&f.id) {
                continue;
            }
            if let Some(g) = &f.exclusive_group
                && !groups.insert(g)
            {
                return Err(invalid(format!("conflicting parameters: {g}")));
            }
            let value = f.parse(self.value(f), true)?;
            let mut parent = &mut out;
            for k in &f.path[..f.path.len() - 1] {
                parent = parent
                    .entry(k.clone())
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .expect("validated disjoint paths");
            }
            parent.insert(f.path.last().unwrap().clone(), value);
        }
        Ok(Value::Object(out))
    }
}

pub(super) fn merge(target: &mut Value, source: Value) {
    match (target, source) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                merge(a.entry(k).or_insert(Value::Null), v);
            }
        }
        (a, b) => *a = b,
    }
}

pub fn builtin(id: &str) -> Option<Schema> {
    static REGISTRY: std::sync::LazyLock<Vec<Schema>> = std::sync::LazyLock::new(|| {
        let registry: Value = serde_json::from_str(include_str!("parameter_defaults.json"))
            .expect("bundled parameter definitions");
        let fields = registry["fields"].as_array().unwrap();
        registry["schemas"]
            .as_array()
            .unwrap()
            .iter()
            .map(|schema| {
                let mut s = schema.clone();
                s["fields"] = Value::Array(
                    schema["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|i| fields[i.as_u64().unwrap() as usize].clone())
                        .collect(),
                );
                let schema: Schema = serde_json::from_value(s).expect("bundled schema structure");
                schema
                    .validate(schema.dialect)
                    .expect("bundled schema constraints");
                schema
            })
            .collect()
    });
    REGISTRY.iter().find(|s| s.id == id).cloned()
}
pub fn for_provider(provider: &str) -> Option<Document> {
    let id = match provider {
        "gemini" => "google-level",
        "openai" => "openai-responses",
        "groq" => "groq",
        "mistral" => "mistral",
        "openrouter" => "openrouter",
        "together" => "together",
        "lmstudio" | "ollama" => "local-openai",
        "compatible" | "aiio" | "proxyapi" | "chutes" | "kodikrouter" => "openai-compatible",
        _ => return None,
    };
    builtin(id).map(Document::new)
}

/// Select defaults using the exact Gemini model profiles in the original Python templates.
/// Stored/imported parameter documents are authoritative and do not call this resolver again.
pub fn for_model(provider: &str, model: &str) -> Option<Document> {
    if provider != "gemini" {
        return for_provider(provider);
    }
    let model = model.trim();
    let id = match model {
        "gemini-2.5-pro" => "google-budget-pro",
        "gemini-2.5-flash-lite" => "google-budget-lite",
        "gemini-2.5-flash" => "google-budget",
        _ => "google-level",
    };
    let mut schema = builtin(id)?;
    let (levels, default) = match model {
        "gemini-3.1-flash-lite" | "gemini-3.5-flash-lite" => {
            (Some(&["minimal", "low", "medium", "high"][..]), "minimal")
        }
        "gemini-3.5-flash" | "gemini-3.6-flash" => {
            (Some(&["minimal", "low", "medium", "high"][..]), "medium")
        }
        "gemini-3.7-flash" => (Some(&["low", "medium", "high"][..]), "medium"),
        _ => (None, "low"),
    };
    let budget = id != "google-level";
    if let Some(levels) = levels
        && let Some(f) = schema.fields.iter_mut().find(|f| f.id == "thinking_level")
    {
        f.choices = Some(levels.iter().map(|level| json!(level)).collect());
        f.default = json!(default);
    }
    let alias = model == "gemini-flash-latest";
    let safe = !budget && levels.is_none() && !alias;
    if alias || safe {
        schema.supports.structured_output = Some(false);
        if safe {
            schema.supports.tools_native = Some(false);
            schema.supports.streaming = Some(false);
        }
        for f in &mut schema.fields {
            f.enabled_by_default = alias && f.id == "max_tokens";
        }
    }
    Some(Document::new(schema))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gemini_profiles_select_budget_bounds_levels_and_safe_defaults() {
        for (model, id, min, max, zero) in [
            ("gemini-2.5-pro", "google-budget-pro", 128.0, 32768.0, false),
            ("gemini-2.5-flash", "google-budget", 0.0, 24576.0, true),
            (
                "gemini-2.5-flash-lite",
                "google-budget-lite",
                512.0,
                24576.0,
                true,
            ),
        ] {
            let mut d = for_model("gemini", model).unwrap();
            assert_eq!(d.schema.id, id);
            let f = d
                .schema
                .fields
                .iter()
                .find(|f| f.id == "thinking_budget")
                .unwrap();
            assert_eq!(f.minimum, Some(min));
            assert_eq!(f.maximum, Some(max));
            d.enabled.insert("thinking_budget".into());
            d.values.insert("thinking_budget".into(), json!(0));
            assert_eq!(d.compile(Dialect::GeminiGenerateContent).is_ok(), zero);
        }
        for (model, level) in [
            ("gemini-3.1-flash-lite", "minimal"),
            ("gemini-3.5-flash", "medium"),
            ("gemini-3.7-flash", "medium"),
        ] {
            let d = for_model("gemini", model).unwrap();
            assert_eq!(d.values["thinking_level"], level);
            assert!(d.compile(Dialect::GeminiGenerateContent).is_ok());
        }
        let alias = for_model("gemini", "gemini-flash-latest").unwrap();
        assert_eq!(alias.enabled, BTreeSet::from(["max_tokens".into()]));
        assert!(!alias.structured());
        let unknown = for_model("gemini", "future-model").unwrap();
        assert!(unknown.enabled.is_empty());
        assert!(!unknown.structured() && !unknown.native_tools() && !unknown.streaming());
    }
    #[test]
    fn same_id_retains_value_when_schema_title_and_path_change() {
        let mut d = for_provider("ollama").unwrap();
        d.values.insert("temperature".into(), json!(0.7));
        d.enabled.insert("temperature".into());
        let mut schema = d.schema.clone();
        let field = schema
            .fields
            .iter_mut()
            .find(|f| f.id == "temperature")
            .unwrap();
        field.title = Localized::Plain("Renamed".into());
        field.path = vec!["sampling".into(), "temperature".into()];
        d.change_schema(schema);
        let p = d.compile(Dialect::OpenaiChatCompletions).unwrap();
        assert_eq!(p["sampling"]["temperature"], json!(0.7));
        assert!(p.get("temperature").is_none());
    }
    #[test]
    fn bundled_and_custom_compile_with_disabled_value_retention() {
        let mut d = for_provider("openai").unwrap();
        let mut schema = d.schema.clone();
        schema.fields.push(serde_json::from_value(json!({"id":"custom","path":["extra","value"],"type":"array","default":[1,2],"enabled_by_default":true})).unwrap());
        d.change_schema(schema.clone());
        d.enabled.insert("custom".into());
        d.values.insert("temperature".into(), json!(0.7));
        let p = d.compile(Dialect::OpenaiResponses).unwrap();
        assert_eq!(p["extra"]["value"], json!([1, 2]));
        assert!(p.get("temperature").is_none());
        let restored: Document = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert_eq!(restored, d);
        assert_eq!(restored.values["temperature"], json!(0.7));
        for path in [
            json!(["input"]),
            json!(["text"]),
            json!(["text", "format", "schema"]),
            json!(["provider"]),
            json!(["stream"]),
        ] {
            let mut invalid = schema.clone();
            invalid.fields.last_mut().unwrap().path = serde_json::from_value(path).unwrap();
            assert!(invalid.validate(Dialect::OpenaiResponses).is_err());
        }
        assert!(schema.validate(Dialect::GeminiGenerateContent).is_err());
    }
    #[test]
    fn overlapping_paths_invalid_enums_and_exclusive_groups_rejected() {
        let mut d = for_provider("gemini").unwrap();
        d.enabled.insert("thinking_budget".into());
        assert!(d.compile(Dialect::GeminiGenerateContent).is_err());
        d.enabled.remove("thinking_level");
        assert_eq!(
            d.compile(Dialect::GeminiGenerateContent).unwrap()["generationConfig"]["thinkingConfig"]
                ["thinkingBudget"],
            -1
        );
        d.values.insert("thinking_budget".into(), json!(-2));
        assert!(d.compile(Dialect::GeminiGenerateContent).is_err());
        d.enabled.remove("thinking_budget");
        assert!(d.compile(Dialect::GeminiGenerateContent).is_ok());
        let mut schema = d.schema;
        let mut field = schema.fields[0].clone();
        field.id = "collision".into();
        schema.fields.push(field);
        assert!(schema.validate(Dialect::GeminiGenerateContent).is_err());
    }
}
