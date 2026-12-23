//! Rune-native document projection; no file reading or log admission policy.
use super::features::logs::{MAX_LINES, Projection};
use rune_kit::AnsiLog;

pub(super) struct LogDocument {
    log: AnsiLog,
}

impl Default for LogDocument {
    fn default() -> Self {
        Self {
            log: AnsiLog::with_max_lines(MAX_LINES).overwrite_cr(false),
        }
    }
}

impl LogDocument {
    pub fn view(&self) -> &AnsiLog {
        &self.log
    }

    pub fn reset(&mut self) {
        reset_document(&mut self.log);
    }

    pub fn apply(&mut self, change: Projection<'_>) {
        match change {
            Projection::Reset => self.reset(),
            Projection::Append { line, retained } => {
                self.log.set_max_lines(Some(MAX_LINES));
                append(&mut self.log, line);
                self.log.push("\n");
                self.log.set_max_lines(Some(retained));
                debug_assert_eq!(self.log.line_count(), retained);
            }
        }
    }
}

fn reset_document(document: &mut AnsiLog) {
    document.set_max_lines(Some(0));
    document.reset_style();
    document.set_max_lines(Some(MAX_LINES));
}

fn severity(line: &str) -> Option<&'static str> {
    let mut words = line.split_whitespace();
    let first = words.next();
    let level = match first {
        Some(timestamp) if chrono::DateTime::parse_from_rfc3339(timestamp).is_ok() => words.next(),
        other => other,
    };
    match level {
        Some("ERROR") => Some("\x1b[31m"),
        Some("WARN") => Some("\x1b[33m"),
        Some("INFO") => Some("\x1b[32m"),
        Some("DEBUG" | "TRACE") => Some("\x1b[90m"),
        _ => None,
    }
}

fn append(log: &mut AnsiLog, line: &str) {
    let style = severity(line);
    if let Some(code) = style {
        log.push(code);
    }
    // Native log records are plain text; never interpret embedded terminal controls.
    if line.chars().any(|ch| ch.is_control() && ch != '\t') {
        let safe: String = line
            .chars()
            .map(|ch| {
                if ch.is_control() && ch != '\t' {
                    '\u{fffd}'
                } else {
                    ch
                }
            })
            .collect();
        log.push(&safe);
    } else {
        log.push(line);
    }
    if style.is_some() {
        log.reset_style();
    }
}

#[cfg(test)]
mod tests {
    use super::super::features::logs::{LogDelta, Logs, MAX_BYTES};
    use super::*;
    use rune_kit::AnsiColor;

    #[derive(Default)]
    struct Fixture {
        model: Logs,
        document: LogDocument,
    }
    impl Fixture {
        fn observe(&mut self, result: Result<LogDelta, String>) -> bool {
            self.model
                .observe(result, |change| self.document.apply(change))
        }
        fn copy_text(&self) -> String {
            self.model.copy_text()
        }
    }

    #[test]
    fn log_projection_keeps_ring_identity_and_sanitizes_controls() {
        let mut ui = Fixture::default();
        let text = "2026-12-01T21:00:00Z  WARN native: fixture\n  continuation ERROR text\nINFO event\nplain WARN string\nERROR failed";
        assert!(ui.observe(Ok(LogDelta::fixture(true, text))));
        assert_eq!(ui.copy_text(), text);
        let style = |ui: &Fixture, i| {
            ui.document
                .view()
                .line(i)
                .unwrap()
                .runs()
                .first()
                .and_then(|r| r.style.fg)
        };
        assert_eq!(style(&ui, 0), Some(AnsiColor::Indexed(3)));
        assert_eq!(style(&ui, 1), None);
        assert_eq!(style(&ui, 2), Some(AnsiColor::Indexed(2)));
        assert_eq!(style(&ui, 3), None);
        assert_eq!(style(&ui, 4), Some(AnsiColor::Indexed(1)));
        let old = ui.document.view().line(4).unwrap().clone();
        let epoch = ui.model.epoch();
        assert!(!ui.observe(Ok(LogDelta::fixture(false, ""))));
        assert!(ui.observe(Ok(LogDelta::fixture(false, "DEBUG more"))));
        assert_eq!(ui.model.epoch(), epoch);
        assert_eq!(ui.document.view().line(4), Some(&old));
        assert_eq!(style(&ui, 5), Some(AnsiColor::Indexed(8)));
        let added = (0..499)
            .map(|i| format!("INFO {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        ui.observe(Ok(LogDelta::fixture(false, &added)));
        assert_eq!(ui.document.view().line_count(), MAX_LINES);
        assert_eq!(ui.document.view().line(0).unwrap().seq(), 5);
        assert_eq!(ui.model.epoch(), epoch);
        assert!(ui.observe(Err("read error".into())));
        assert!(!ui.observe(Err("read error".into())));
        assert!(ui.observe(Ok(LogDelta::fixture(true, "INFO \x1b[2Kliteral"))));
        assert_eq!(ui.model.epoch(), epoch + 1);
        assert!(ui.model.error().is_none());
        assert_eq!(ui.document.view().line(0).unwrap().seq(), 505);
        assert_eq!(ui.document.view().plain_text(), "INFO �[2Kliteral\n");
        assert_eq!(ui.copy_text(), "INFO \x1b[2Kliteral");
    }

    #[test]
    fn log_projection_evicts_by_bytes_without_rekeying_survivors() {
        let mut ui = Fixture::default();
        let line = "x".repeat(8000);
        for _ in 0..10 {
            ui.observe(Ok(LogDelta::fixture(false, &line)));
        }
        assert!(ui.model.raw_bytes() <= MAX_BYTES);
        assert_eq!(ui.document.view().line_count(), 8);
        assert_eq!(ui.document.view().line(0).unwrap().seq(), 2);
        assert_eq!(ui.model.epoch(), 0);
    }
}
