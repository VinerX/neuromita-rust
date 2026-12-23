//! Explicit, read-only provider catalog check. Does not generate a completion or persist a draft.
use super::{PresetCatalogError, PresetProtocol, SecretKey};
use reqwest::Url;
use serde_json::Value;
use std::{collections::BTreeMap, time::Duration};

pub struct PresetProbe {
    pub protocol: PresetProtocol,
    pub endpoint: String,
    /// None means resolve the saved credential; Some(empty) means unauthenticated.
    pub key: Option<SecretKey>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeModel {
    pub id: String,
    pub name: String,
    pub free: Option<bool>,
    pub context_length: Option<u64>,
    pub canonical_slug: Option<String>,
    pub currency: Option<String>,
    pub pricing: BTreeMap<String, f64>,
    pub rate_limits: BTreeMap<String, Value>,
    pub latency: Option<f64>,
    pub tokens_per_second: Option<f64>,
    pub max_completion_tokens: Option<u64>,
}

fn invalid(reason: &str) -> PresetCatalogError {
    PresetCatalogError::Invalid(reason.into())
}

pub fn model_catalog_url(
    protocol: PresetProtocol,
    endpoint: &str,
) -> Result<Url, PresetCatalogError> {
    let mut url = Url::parse(endpoint).map_err(|_| invalid("invalid provider endpoint"))?;
    let local = url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if (url.scheme() != "https" && !(url.scheme() == "http" && local))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid(
            "endpoint requires HTTPS or loopback HTTP, without credentials/query/fragment",
        ));
    }
    let path = url.path().trim_end_matches('/');
    let path = match protocol {
        PresetProtocol::Gemini => format!("{path}/models"),
        PresetProtocol::OpenAi(_) => {
            let base = path
                .strip_suffix("/chat/completions")
                .or_else(|| path.strip_suffix("/responses"))
                .ok_or_else(|| invalid("model catalog URL cannot be derived from this endpoint"))?;
            format!("{base}/models")
        }
    };
    url.set_path(&path);
    Ok(url)
}

async fn read_page(
    client: &reqwest::Client,
    url: Url,
    protocol: PresetProtocol,
    key: Option<&SecretKey>,
) -> Result<Value, String> {
    let mut request = client.get(url);
    if let Some(key) = key.filter(|key| !key.expose().is_empty()) {
        if key
            .expose()
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("Invalid API key".into());
        }
        request = match protocol {
            PresetProtocol::Gemini => request.header("x-goog-api-key", key.expose()),
            PresetProtocol::OpenAi(_) => request.bearer_auth(key.expose()),
        };
    } else if protocol == PresetProtocol::Gemini {
        return Err("Gemini requires an API key".into());
    }
    let mut response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            "Connection timed out"
        } else {
            "Provider connection failed"
        }
        .to_owned()
    })?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Failed to read model catalog")?
    {
        if bytes.len().saturating_add(chunk.len()) > 8 * 1024 * 1024 {
            return Err("Model catalog exceeds 8 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid model catalog response".into())
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
}
fn integer(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|v| *v > 0)
}
fn scalar(value: &Value) -> bool {
    value.is_number()
        || value.is_boolean()
        || value.as_str().is_some_and(|s| {
            !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
        })
}
fn short_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
        .map(str::to_owned)
}
fn alias<'a>(entry: &'a Value, top: &'a Value, aliases: &[&str]) -> Option<&'a Value> {
    [entry, top].into_iter().find_map(|source| {
        aliases
            .iter()
            .find_map(|key| source.get(key).filter(|v| scalar(v)))
    })
}
fn normalized_metrics(
    entry: &Value,
    top: &Value,
    keys: &[&str],
    aliases: &[(&str, &[&str])],
) -> BTreeMap<String, Value> {
    for source in [entry, top] {
        for key in keys {
            if let Some(values) = source.get(key).and_then(Value::as_object) {
                let result: BTreeMap<_, _> = values
                    .iter()
                    .filter(|(k, v)| {
                        k.len() <= 96
                            && !k.is_empty()
                            && !k.chars().any(char::is_control)
                            && scalar(v)
                    })
                    .take(64)
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if !result.is_empty() {
                    return result;
                }
            }
        }
    }
    aliases
        .iter()
        .filter_map(|(key, names)| alias(entry, top, names).map(|v| ((*key).to_owned(), v.clone())))
        .collect()
}
fn model_info(protocol: PresetProtocol, value: &Value, host: &str) -> Option<ProbeModel> {
    let gemini = protocol == PresetProtocol::Gemini;
    if gemini
        && value
            .get("supportedGenerationMethods")
            .and_then(Value::as_array)
            .is_some_and(|methods| {
                !methods
                    .iter()
                    .any(|method| method.as_str() == Some("generateContent"))
            })
    {
        return None;
    }
    let id = value
        .as_str()
        .or_else(|| {
            value
                .get(if gemini { "name" } else { "id" })
                .and_then(Value::as_str)
        })
        .or_else(|| value["name"].as_str())?
        .trim();
    let id = if gemini {
        id.strip_prefix("models/").unwrap_or(id)
    } else {
        id
    };
    if id.is_empty() || id.len() > 256 || id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let top = &value["top_provider"];
    let name = short_text(&value[if gemini { "displayName" } else { "name" }])
        .unwrap_or_else(|| id.to_owned());
    let context_length = alias(
        value,
        top,
        &[
            "inputTokenLimit",
            "context_length",
            "context_window",
            "top_provider_context_length",
        ],
    )
    .and_then(integer);
    let max_completion_tokens = alias(
        value,
        top,
        &["outputTokenLimit", "max_completion_tokens", "max_tokens"],
    )
    .and_then(integer);
    let prices = normalized_metrics(
        value,
        top,
        &["pricing"],
        &[
            (
                "prompt",
                &[
                    "prompt",
                    "input",
                    "input_price",
                    "input_cost",
                    "prompt_price",
                    "prompt_cost",
                    "input_token_price",
                ],
            ),
            (
                "completion",
                &[
                    "completion",
                    "output",
                    "output_price",
                    "output_cost",
                    "completion_price",
                    "completion_cost",
                    "output_token_price",
                ],
            ),
            ("request", &["request", "request_price", "request_cost"]),
            (
                "internal_reasoning",
                &[
                    "internal_reasoning",
                    "reasoning",
                    "reasoning_price",
                    "reasoning_cost",
                ],
            ),
            (
                "input_cache_read",
                &[
                    "input_cache_read",
                    "cache_read",
                    "cache_read_price",
                    "cache_read_cost",
                    "cache_read_token_price",
                ],
            ),
            (
                "input_cache_write",
                &[
                    "input_cache_write",
                    "cache_write",
                    "cache_write_price",
                    "cache_write_cost",
                    "cache_write_token_price",
                ],
            ),
        ],
    );
    let host_is = |suffix: &str| {
        host == suffix
            || host
                .strip_suffix(suffix)
                .is_some_and(|prefix| prefix.ends_with('.'))
    };
    let unit = if host_is("chutes.ai") {
        1_000_000.0
    } else {
        1.0
    };
    let pricing: BTreeMap<_, _> = prices
        .iter()
        .filter_map(|(k, v)| {
            number(v)
                .map(|n| n / unit)
                .filter(|n| (*n * 1_000_000.0).is_finite())
                .map(|n| (k.clone(), n))
        })
        .collect();
    let currency = alias(value, top, &["currency"])
        .and_then(short_text)
        .map(|s| s.to_uppercase())
        .or_else(|| (host_is("proxyapi.ru") || host_is("kodikrouter.ru")).then(|| "RUB".into()));
    let free = value["is_free"].as_bool().or_else(|| {
        if matches!(
            protocol,
            PresetProtocol::OpenAi(super::openai::OpenAiProtocol::OpenRouter)
        ) && id.ends_with(":free")
        {
            Some(true)
        } else if pricing.values().any(|v| *v > 0.0) {
            Some(false)
        } else if pricing.get("prompt") == Some(&0.0) && pricing.get("completion") == Some(&0.0) {
            Some(true)
        } else {
            None
        }
    });
    let rate_limits = normalized_metrics(
        value,
        top,
        &["per_request_limits", "rate_limits"],
        &[
            ("requests_per_minute", &["requests_per_minute", "rpm"]),
            ("requests_per_day", &["requests_per_day", "rpd"]),
            ("tokens_per_minute", &["tokens_per_minute", "tpm"]),
            ("tokens_per_day", &["tokens_per_day", "tpd"]),
            ("images_per_minute", &["images_per_minute", "ipm"]),
            ("images_per_day", &["images_per_day", "ipd"]),
        ],
    );
    Some(ProbeModel {
        id: id.into(),
        name,
        free,
        context_length,
        max_completion_tokens,
        canonical_slug: short_text(&value["canonical_slug"]),
        currency,
        pricing,
        rate_limits,
        latency: number(&value["latency"]),
        tokens_per_second: number(&value["tokens_per_second"]),
    })
}
fn parse_models(
    protocol: PresetProtocol,
    page: &Value,
    host: &str,
    models: &mut BTreeMap<String, ProbeModel>,
) -> Result<(), String> {
    let entries = page
        .get(if protocol == PresetProtocol::Gemini {
            "models"
        } else {
            "data"
        })
        .and_then(Value::as_array)
        .or_else(|| page.get("models").and_then(Value::as_array))
        .ok_or("Model catalog response has no model list")?;
    for value in entries {
        if let Some(model) = model_info(protocol, value, host) {
            models.entry(model.id.clone()).or_insert(model);
        }
        if models.len() > 20_000 {
            return Err("Model catalog exceeds 20000 entries".into());
        }
    }
    Ok(())
}

pub async fn check(probe: PresetProbe) -> Result<Vec<ProbeModel>, String> {
    let url = model_catalog_url(probe.protocol, &probe.endpoint).map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "Could not initialize provider client")?;
    let mut models = BTreeMap::new();
    let mut next = None::<String>;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..32 {
        let mut page_url = url.clone();
        if let Some(token) = next.take() {
            page_url.query_pairs_mut().append_pair("pageToken", &token);
        }
        let page = read_page(&client, page_url, probe.protocol, probe.key.as_ref()).await?;
        parse_models(
            probe.protocol,
            &page,
            url.host_str().unwrap_or_default(),
            &mut models,
        )?;
        if probe.protocol != PresetProtocol::Gemini {
            return Ok(models.into_values().collect());
        }
        match page
            .get("nextPageToken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            None => return Ok(models.into_values().collect()),
            Some(token) if token.len() <= 4096 && seen.insert(token.to_owned()) => {
                next = Some(token.into())
            }
            _ => return Err("Invalid model catalog pagination".into()),
        }
    }
    Err("Model catalog exceeds 32 pages".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generation::openai::OpenAiProtocol;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn catalog_urls_preserve_local_prefix_and_gemini_base() {
        let p = PresetProtocol::OpenAi(OpenAiProtocol::Ollama);
        assert_eq!(
            model_catalog_url(p, "http://127.0.0.1:11434/proxy/v1/chat/completions")
                .unwrap()
                .as_str(),
            "http://127.0.0.1:11434/proxy/v1/models"
        );
        assert_eq!(
            model_catalog_url(PresetProtocol::Gemini, "https://example.com/v1beta/")
                .unwrap()
                .as_str(),
            "https://example.com/v1beta/models"
        );
        for url in [
            "http://example.com/v1/chat/completions",
            "https://example.com/v1/chat/completions?key=secret",
            "https://user@example.com/v1/chat/completions",
        ] {
            assert!(model_catalog_url(p, url).is_err());
        }
    }

    async fn fixture(
        status: &str,
        body: &str,
        expected: &str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let expected = expected.to_owned();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).await.unwrap();
                request.push(byte[0]);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with(&expected));
            stream.write_all(response.as_bytes()).await.unwrap();
            request
        });
        (endpoint, task)
    }

    #[tokio::test]
    async fn authenticated_check_lists_models_without_generation() {
        let (endpoint, server) = fixture("200 OK", r#"{"data":[{"id":"model-b"},{"id":"model-a","context_length":4096},{"id":"model-a"}]}"#, "GET /v1/models HTTP/1.1").await;
        let models = check(PresetProbe {
            protocol: PresetProtocol::OpenAi(OpenAiProtocol::Ollama),
            endpoint,
            key: Some(SecretKey::new("fixture-key")),
        })
        .await
        .unwrap();
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["model-a", "model-b"]
        );
        assert_eq!(models[0].context_length, Some(4096));
        assert!(
            server
                .await
                .unwrap()
                .to_lowercase()
                .contains("authorization: bearer fixture-key")
        );
    }

    #[test]
    fn catalog_metadata_normalizes_aliases_units_and_unknowns() {
        use serde_json::json;
        let protocol = PresetProtocol::OpenAi(OpenAiProtocol::Chutes);
        let m=model_info(protocol,&json!({"id":"a","name":"Alpha","canonical_slug":"other","top_provider":{"context_window":"65536","max_tokens":4096,"currency":"rub","rpm":12},"input_price":"2.5","output_price":4,"cache_read_cost":"0.1","latency":"2.0","tokens_per_second":35.5}),"api.chutes.ai").unwrap();
        assert_eq!(m.context_length, Some(65536));
        assert_eq!(m.max_completion_tokens, Some(4096));
        assert_eq!(m.pricing["prompt"], 2.5 / 1_000_000.0);
        assert_eq!(m.pricing["completion"], 4.0 / 1_000_000.0);
        assert_eq!(m.currency.as_deref(), Some("RUB"));
        assert_eq!(m.rate_limits["requests_per_minute"], 12);
        assert_eq!(m.free, Some(false));
        assert_eq!(m.tokens_per_second, Some(35.5));
        let m = model_info(protocol, &json!({"id":"unknown"}), "example.invalid").unwrap();
        assert_eq!(m.free, None);
        assert!(m.pricing.is_empty());
        assert!(m.rate_limits.is_empty());
        let m=model_info(PresetProtocol::Gemini,&json!({"name":"models/gemini-2.5-pro","inputTokenLimit":8192,"outputTokenLimit":2048,"supportedGenerationMethods":["generateContent"]}),"example.invalid").unwrap();
        assert_eq!(m.id, "gemini-2.5-pro");
        assert_eq!(m.context_length, Some(8192));
        assert_eq!(m.max_completion_tokens, Some(2048));
        assert!(
            model_info(
                PresetProtocol::Gemini,
                &json!({"name":"models/embed","supportedGenerationMethods":["embedContent"]}),
                "example.invalid"
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn failed_check_reports_status_without_echoing_secret() {
        let (endpoint, server) = fixture(
            "401 Unauthorized",
            r#"{"error":"fixture-key"}"#,
            "GET /v1/models HTTP/1.1",
        )
        .await;
        let error = check(PresetProbe {
            protocol: PresetProtocol::OpenAi(OpenAiProtocol::Compatible),
            endpoint,
            key: Some(SecretKey::new("fixture-key")),
        })
        .await
        .unwrap_err();
        assert_eq!(error, "HTTP 401");
        server.await.unwrap();
    }
}
