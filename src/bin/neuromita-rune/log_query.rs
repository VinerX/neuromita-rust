//! Selection and ordering are shared by the visible journal and the clipboard.
use super::{Format, is_issue};
use neuromita::diagnostics::attempt::Attempt;

fn canonical_request_id(id: &str) -> Option<uuid::Uuid> {
    let request = uuid::Uuid::try_parse(id).ok()?;
    (!request.is_nil() && request.hyphenated().to_string() == id).then_some(request)
}

pub(super) fn attempt(line: &str) -> Option<(Attempt, Option<uuid::Uuid>)> {
    let (prefix, _) = line.split_once("neuromita::diagnostics::attempt: ")?;
    let (first, rest) = prefix.trim_start().split_once(char::is_whitespace)?;
    let (level, span) = if chrono::DateTime::parse_from_rfc3339(first).is_ok() {
        rest.trim_start().split_once(char::is_whitespace)?
    } else {
        (first, rest)
    };
    if !matches!(level, "INFO" | "WARN") {
        return None;
    }
    let span_id = span
        .trim()
        .strip_prefix("generation{")
        .and_then(|span| span.strip_suffix("}:"))
        .and_then(|fields| unique_field(fields, "request_id="))
        .and_then(canonical_request_id);
    let event = Attempt::parse(line)?;
    let request = match (event.request_id.map(|id| id.0), span_id) {
        (Some(id), Some(other)) if id != other => None,
        (id, from_span) => id.or(from_span),
    };
    Some((event, request))
}

fn unique_field<'a>(fields: &'a str, key: &str) -> Option<&'a str> {
    let mut values = fields
        .split_whitespace()
        .filter_map(|word| word.strip_prefix(key));
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

pub(super) fn failed_request_id(line: &str) -> Option<uuid::Uuid> {
    let (_, event) = line.split_once("neuromita::diagnostics::generation: ")?;
    let event = event.strip_prefix("text generation failed ").or_else(|| {
        let (location, message) = event.split_once(' ')?;
        let (file, line) = location.strip_suffix(':')?.rsplit_once(':')?;
        if !file.ends_with(".rs") || line.parse::<u32>().is_err() {
            return None;
        }
        message.strip_prefix("text generation failed ")
    })?;
    canonical_request_id(unique_field(event, "request_id=")?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HttpFailure {
    pub request: uuid::Uuid,
    pub status: u16,
}

impl HttpFailure {
    fn parse(line: &str) -> Option<Self> {
        let (prefix, rest) = line.split_once("neuromita::diagnostics::generation: ")?;
        let mut words = prefix.split_whitespace();
        chrono::DateTime::parse_from_rfc3339(words.next()?).ok()?;
        if words.next() != Some("WARN") || words.next().is_some() {
            return None;
        }
        let (_, fields) = rest.split_once("text generation failed ")?;
        let field = |key| unique_field(fields, key);
        if field("stage=")? != "ProviderHttp" {
            return None;
        }
        let id = field("request_id=")?;
        let request = canonical_request_id(id)?;
        let code = field("http_status=")?;
        let status = code.parse::<u16>().ok()?;
        (code.len() == 3 && (400..=599).contains(&status)).then_some(Self { request, status })
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    #[default]
    All,
    Requests,
    Services,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    #[default]
    Chronological,
    Newest,
    IssuesFirst,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Column {
    Time,
    Level,
    System,
    Provider,
    Model,
    Event,
}

impl Column {
    pub const ALL: [Self; 6] = [
        Self::Time,
        Self::Level,
        Self::System,
        Self::Provider,
        Self::Model,
        Self::Event,
    ];
}

#[derive(Default)]
pub(crate) struct Row {
    pub cells: [String; Column::ALL.len()],
    pub timestamp: Option<chrono::DateTime<chrono::FixedOffset>>,
    pub display: String,
}

impl Row {
    pub fn cell(&self, column: Column) -> &str {
        &self.cells[column as usize]
    }
}

#[derive(Default)]
pub(super) struct Query {
    pub(super) scope: Scope,
    pub(super) order: Order,
    pub(super) needle: String,
    pub(super) filters: [String; Column::ALL.len()],
    pub(super) sort: Option<(Column, bool)>,
}

impl Query {
    pub(super) fn active(&self) -> bool {
        !self.needle.is_empty()
            || self.scope != Scope::All
            || self.order != Order::Chronological
            || self.sort.is_some()
            || self.filters.iter().any(|f| !f.is_empty())
    }

    pub(super) fn cycle_scope(&mut self) {
        self.scope = match self.scope {
            Scope::All => Scope::Requests,
            Scope::Requests => Scope::Services,
            Scope::Services => Scope::All,
        };
    }

    pub(super) fn cycle_order(&mut self) {
        self.sort = None;
        self.order = match self.order {
            Order::Chronological => Order::Newest,
            Order::Newest => Order::IssuesFirst,
            Order::IssuesFirst => Order::Chronological,
        };
    }

    fn visible(&self, format: &Format, line: &str) -> Option<Row> {
        if format.issues_only && !is_issue(line) {
            return None;
        }
        if self.scope != Scope::All {
            let request = matches!(
                super::target(line),
                Some(
                    "attempt"
                        | "provider"
                        | "generation"
                        | "acceptance"
                        | "context_preparation"
                        | "retrieval"
                )
            );
            if request != (self.scope == Scope::Requests) {
                return None;
            }
        }
        let row = format.row(line);
        if !format.technical
            && self
                .filters
                .iter()
                .zip(&row.cells)
                .any(|(needle, cell)| !needle.is_empty() && !cell.to_lowercase().contains(needle))
        {
            return None;
        }
        // Search only the allowlisted text visible on screen.
        if !self.needle.is_empty() {
            let folded = if format.technical {
                row.display.to_lowercase()
            } else {
                row.cells.join(" ").to_lowercase()
            };
            if !self
                .needle
                .split_whitespace()
                .all(|term| folded.contains(term))
            {
                return None;
            }
        }
        Some(row)
    }

    pub(super) fn last_failure<'a>(
        &self,
        format: &Format,
        lines: impl Iterator<Item = &'a str>,
    ) -> Option<HttpFailure> {
        lines
            .filter_map(|line| {
                let failure = HttpFailure::parse(line)?;
                self.visible(format, line)?;
                Some(failure)
            })
            .last()
    }

    pub(super) fn project<'a>(
        &self,
        format: &Format,
        lines: impl Iterator<Item = &'a str>,
    ) -> Vec<String> {
        self.rows(format, lines)
            .into_iter()
            .map(|row| row.display)
            .collect()
    }

    pub(super) fn rows<'a>(
        &self,
        format: &Format,
        lines: impl Iterator<Item = &'a str>,
    ) -> Vec<Row> {
        let mut visible: Vec<_> = lines
            .filter_map(|line| self.visible(format, line))
            .collect();
        if !format.technical
            && let Some((column, descending)) = self.sort
        {
            visible.sort_by(|a, b| {
                let order = match column {
                    Column::Time => a.timestamp.cmp(&b.timestamp),
                    _ => a.cell(column).cmp(b.cell(column)),
                };
                if descending { order.reverse() } else { order }
            });
            return visible;
        }
        match self.order {
            Order::Chronological => {}
            Order::Newest => visible.reverse(),
            Order::IssuesFirst => {
                visible.reverse();
                visible.sort_by_key(|row| match row.cell(Column::Level) {
                    "ERROR" => 0,
                    "WARN" => 1,
                    _ => 2,
                });
            }
        }
        visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_uses_a_single_visible_terminal_http_failure() {
        let line = "2026-12-29T18:17:12.123Z WARN neuromita::diagnostics::generation: src/request/diagnostics.rs:100: text generation failed request_id=224ac41f-1e1b-42da-bb7f-7d820c55e51a stage=ProviderHttp http_status=400 complete=true";
        let first = HttpFailure::parse(line).unwrap();
        let other = line.replace("224ac41f", "525ac41f").replace("400", "403");
        let second = HttpFailure::parse(&other).unwrap();
        let format = Format::default();
        let mut query = Query::default();
        for order in [Order::Chronological, Order::Newest, Order::IssuesFirst] {
            query.order = order;
            assert_eq!(
                query.last_failure(&format, [line, other.as_str()].into_iter()),
                Some(second)
            );
        }
        query.needle = "400".into();
        assert_eq!(
            query.last_failure(&format, [line, other.as_str()].into_iter()),
            Some(first)
        );
        query.needle = "224ac41f".into();
        assert!(query.last_failure(&format, [line].into_iter()).is_none());
        query.needle.clear();
        query.scope = Scope::Services;
        assert!(query.last_failure(&format, [line].into_iter()).is_none());
        for bad in [
            line.replace("400", "200"),
            line.replace("ProviderHttp", "ProviderTimeout"),
            line.replace("::generation:", "::provider:"),
            line.replace("WARN", "INFO"),
            line.replace("224ac41f", "not-an-id"),
            format!("{line} http_status=503"),
            format!("{line} stage=ProviderHttp"),
            format!("{line} request_id=another"),
            format!("junk {line}"),
            line.replace("text generation failed", "retry"),
        ] {
            assert!(HttpFailure::parse(&bad).is_none());
        }
    }
}
