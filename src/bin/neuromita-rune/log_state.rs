//! Bounded projection of the native session log; Rune owns virtual rows and styling.
use super::log_document::LogDocument;
use super::theme::{self, c};
use rune_kit::{AnsiLog, AnsiPalette, Kit};

use super::{
    features::logs::{LogDelta, Logs, ReadPlan},
    file_work::FileWork,
    log_reader::LogCursor,
    state::State,
};
use std::{path::PathBuf, time::Duration};
use uuid::Uuid;

pub(super) struct LogUi {
    model: Logs,
    cursor: LogCursor,
    work: Option<(Uuid, FileWork<(LogCursor, LogDelta)>)>,
    document: LogDocument,
}

impl Default for LogUi {
    fn default() -> Self {
        Self {
            model: Default::default(),
            cursor: Default::default(),
            work: None,
            document: Default::default(),
        }
    }
}

impl LogUi {
    pub fn model(&self) -> &Logs {
        &self.model
    }
    pub fn set_folder_error(&mut self, error: Option<String>) -> bool {
        self.model.set_folder_error(error)
    }
    pub fn document(&self) -> &AnsiLog {
        self.document.view()
    }
    pub fn is_empty(&self) -> bool {
        self.model.is_empty()
    }
    pub fn copy_text(&self) -> String {
        self.model.copy_text()
    }

    pub fn bind(&mut self, path: PathBuf) {
        if !self.model.bind(path) {
            return;
        }
        self.work = None;
        self.cursor = LogCursor::default();
        self.document.reset();
    }

    pub fn start_read(&mut self, interactive: bool, wake: Option<rune::AppHandle<State>>) -> bool {
        let ticket = Uuid::new_v4();
        let path = match self.model.begin_read(ticket, interactive) {
            ReadPlan::Start(path) => path,
            ReadPlan::Joined => return true,
            ReadPlan::Unchanged => return false,
        };
        let cursor = self.cursor.clone();
        match FileWork::spawn("neuromita-log-read", wake, move || cursor.read(&path)) {
            Ok(work) => {
                self.work = Some((ticket, work));
                interactive
            }
            Err(error) => {
                let loading = self.model.finish_read(ticket).unwrap_or_default();
                self.observe(Err(error)) || loading
            }
        }
    }

    pub fn poll_read(&mut self) -> bool {
        let Some((ticket, result)) = self
            .work
            .as_ref()
            .and_then(|(ticket, work)| work.poll().map(|result| (*ticket, result)))
        else {
            return false;
        };
        self.work = None;
        let Some(loading) = self.model.finish_read(ticket) else {
            return false;
        };
        let delta = result.map(|(cursor, delta)| {
            self.cursor = cursor;
            delta
        });
        self.observe(delta) || loading
    }

    pub fn tick(&mut self, active: bool, now: f64) -> (bool, Option<Duration>) {
        self.model.tick(active, now)
    }

    #[cfg(test)]
    pub(super) fn reading(&self) -> bool {
        self.model.reading()
    }
    #[cfg(test)]
    pub(super) fn scheduled(&self) -> bool {
        self.model.scheduled()
    }

    pub fn observe(&mut self, result: Result<LogDelta, String>) -> bool {
        let document = &mut self.document;
        self.model.observe(result, |change| document.apply(change))
    }
}

pub(super) fn palette(kit: &Kit) -> AnsiPalette {
    let mut palette = AnsiPalette::from_kit(kit);
    palette.default_fg = c(theme::TEXT);
    palette.default_bg = c(theme::PANEL);
    palette.colors[1] = c(theme::DANGER);
    palette.colors[2] = c(theme::SUCCESS);
    palette.colors[3] = c(theme::SETTINGS_WARNING);
    palette.colors[8] = c(theme::SUBTLE);
    palette
}
