//! Session-log semantic owner: source, read admission, bounded raw records and cadence.
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

pub const MAX_BYTES: usize = 64 * 1024;
pub const MAX_LINES: usize = 500;
const LOG_REFRESH_SECONDS: f64 = 2.0;

pub struct LogDelta {
    pub reset: bool,
    pub lines: VecDeque<String>,
}

impl LogDelta {
    #[cfg(test)]
    pub fn fixture(reset: bool, text: &str) -> Self {
        Self {
            reset,
            lines: text.lines().map(str::to_owned).collect(),
        }
    }
}

pub enum ReadPlan {
    Start(PathBuf),
    Joined,
    Unchanged,
}

pub enum Projection<'a> {
    Reset,
    Append { line: &'a str, retained: usize },
}

#[derive(Default)]
pub struct Logs {
    path: Option<PathBuf>,
    source_epoch: u64,
    pending: Option<Uuid>,
    loading: bool,
    deadline: Option<f64>,
    raw: VecDeque<String>,
    raw_bytes: usize,
    error: Option<String>,
    folder_error: Option<String>,
    epoch: u64,
}

impl Logs {
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    pub fn source_epoch(&self) -> u64 {
        self.source_epoch
    }
    pub fn loading(&self) -> bool {
        self.loading
    }
    pub fn reading(&self) -> bool {
        self.pending.is_some()
    }
    #[cfg(test)]
    pub fn scheduled(&self) -> bool {
        self.deadline.is_some()
    }
    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }
    pub fn folder_error(&self) -> Option<&str> {
        self.folder_error.as_deref()
    }
    pub fn set_folder_error(&mut self, error: Option<String>) -> bool {
        if self.folder_error == error {
            return false;
        }
        self.folder_error = error;
        true
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    #[cfg(test)]
    pub fn raw_bytes(&self) -> usize {
        self.raw_bytes
    }

    pub fn bind(&mut self, path: PathBuf) -> bool {
        if self.path.as_ref() == Some(&path) {
            return false;
        }
        self.path = Some(path);
        self.source_epoch = self
            .source_epoch
            .checked_add(1)
            .expect("log source epoch exhausted");
        self.pending = None;
        self.loading = false;
        self.deadline = None;
        self.folder_error = None;
        self.reset();
        true
    }

    pub fn begin_read(&mut self, ticket: Uuid, interactive: bool) -> ReadPlan {
        if self.reading() {
            return if interactive && !std::mem::replace(&mut self.loading, true) {
                ReadPlan::Joined
            } else {
                ReadPlan::Unchanged
            };
        }
        let Some(path) = self.path.clone() else {
            return ReadPlan::Unchanged;
        };
        self.pending = Some(ticket);
        self.loading = interactive;
        ReadPlan::Start(path)
    }

    pub fn finish_read(&mut self, ticket: Uuid) -> Option<bool> {
        if self.pending != Some(ticket) {
            return None;
        }
        self.pending = None;
        Some(std::mem::take(&mut self.loading))
    }

    pub fn tick(&mut self, active: bool, now: f64) -> (bool, Option<Duration>) {
        if !active || !now.is_finite() {
            self.deadline = None;
            return (false, None);
        }
        let deadline = self.deadline.get_or_insert(now + LOG_REFRESH_SECONDS);
        let refresh = now >= *deadline;
        if refresh {
            *deadline = now + LOG_REFRESH_SECONDS;
        }
        (
            refresh,
            Some(Duration::from_secs_f64((*deadline - now).max(0.0))),
        )
    }

    pub fn copy_text(&self) -> String {
        let mut text = String::with_capacity(self.raw_bytes);
        for (i, line) in self.raw.iter().enumerate() {
            if i != 0 {
                text.push('\n');
            }
            text.push_str(line);
        }
        text
    }

    fn reset(&mut self) {
        self.epoch = self
            .epoch
            .checked_add(1)
            .expect("log document epoch exhausted");
        self.raw.clear();
        self.raw_bytes = 0;
        self.error = None;
    }

    pub fn observe(
        &mut self,
        result: Result<LogDelta, String>,
        mut project: impl FnMut(Projection<'_>),
    ) -> bool {
        let delta = match result {
            Ok(delta) => delta,
            Err(error) => {
                if self.error.as_ref() == Some(&error) {
                    return false;
                }
                self.error = Some(error);
                return true;
            }
        };
        let recovered = self.error.take().is_some();
        if delta.reset {
            self.reset();
            project(Projection::Reset);
        }
        let changed = delta.reset || recovered || !delta.lines.is_empty();
        for line in delta.lines {
            let bytes = line.len() + 1;
            while self.raw.len() >= MAX_LINES || self.raw_bytes.saturating_add(bytes) > MAX_BYTES {
                let Some(old) = self.raw.pop_front() else {
                    break;
                };
                self.raw_bytes -= old.len() + 1;
            }
            let retain = bytes <= MAX_BYTES;
            project(Projection::Append {
                line: &line,
                retained: self.raw.len() + usize::from(retain),
            });
            if retain {
                self.raw_bytes += bytes;
                self.raw.push_back(line);
            }
        }
        changed
    }
}
