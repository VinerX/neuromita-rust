//! Semantic gallery state; images, filesystem tasks and native zoom belong to the adapter.
use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};
use uuid::Uuid;

pub const PAGE_SIZE: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    pub path: PathBuf,
    pub modified: SystemTime,
    pub bytes: u64,
}

impl Photo {
    pub fn key(&self) -> String {
        use std::fmt::Write;
        let mut key = String::from("gallery-photo-");
        for b in self.path.as_os_str().as_encoded_bytes() {
            write!(&mut key, "{b:02x}").unwrap();
        }
        key
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Page(usize),
    Reverse,
    Close,
    Step(i32),
}

pub struct Gallery {
    directory: Option<PathBuf>,
    photos: Result<Vec<Photo>, String>,
    page: usize,
    newest_first: bool,
    selected: Option<usize>,
    epoch: u64,
    scan: Option<Uuid>,
    folder_error: Option<String>,
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            directory: None,
            photos: Ok(Vec::new()),
            page: 0,
            newest_first: true,
            selected: None,
            epoch: 0,
            scan: None,
            folder_error: None,
        }
    }
}

impl Gallery {
    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }
    pub fn photos(&self) -> &Result<Vec<Photo>, String> {
        &self.photos
    }
    pub fn page(&self) -> usize {
        self.page
    }
    pub fn newest_first(&self) -> bool {
        self.newest_first
    }
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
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
    pub fn loading(&self) -> bool {
        self.scan.is_some()
    }
    pub fn count(&self) -> usize {
        self.photos.as_ref().map_or(0, Vec::len)
    }
    pub fn pages(&self) -> usize {
        self.count().div_ceil(PAGE_SIZE).max(1)
    }
    pub fn photo(&self, index: usize) -> Option<&Photo> {
        self.photos.as_ref().ok()?.get(index)
    }

    fn advance(&mut self) {
        self.epoch = self.epoch.checked_add(1).expect("gallery epoch exhausted");
    }

    pub fn bind(&mut self, directory: PathBuf) -> bool {
        if self.directory.as_ref() == Some(&directory) {
            return false;
        }
        self.directory = Some(directory);
        self.scan = None;
        self.folder_error = None;
        self.photos = Ok(Vec::new());
        self.page = 0;
        self.leave();
        true
    }

    pub fn leave(&mut self) {
        self.selected = None;
        self.advance();
    }

    pub fn visible_indices(&self) -> impl Iterator<Item = usize> + '_ {
        let start = self.page * PAGE_SIZE;
        (start..(start + PAGE_SIZE).min(self.count())).map(|i| {
            if self.newest_first {
                i
            } else {
                self.count() - 1 - i
            }
        })
    }

    pub fn begin_scan(&mut self, ticket: Uuid) -> Option<PathBuf> {
        if self.loading() {
            return None;
        }
        let path = self.directory.clone()?;
        self.scan = Some(ticket);
        Some(path)
    }

    pub fn complete_scan(&mut self, ticket: Uuid, result: Result<Vec<Photo>, String>) -> bool {
        if self.scan != Some(ticket) {
            return false;
        }
        self.scan = None;
        self.replace(result);
        true
    }

    pub fn replace(&mut self, result: Result<Vec<Photo>, String>) {
        self.photos = result;
        self.page = self.page.min(self.pages() - 1);
        self.leave();
    }

    pub fn select(&mut self, epoch: u64, expected: &Photo) -> bool {
        if epoch != self.epoch || self.selected.is_some() {
            return false;
        }
        let index = self
            .visible_indices()
            .find(|i| self.photo(*i) == Some(expected));
        let Some(index) = index else {
            return false;
        };
        self.selected = Some(index);
        self.advance();
        true
    }

    pub fn open_path(&self, epoch: u64, expected: &Photo) -> Option<&Path> {
        if epoch != self.epoch {
            return None;
        }
        self.selected
            .and_then(|i| self.photo(i))
            .filter(|photo| *photo == expected)
            .map(|p| p.path.as_path())
    }

    pub fn act(&mut self, epoch: u64, action: Action) -> bool {
        if epoch != self.epoch {
            return false;
        }
        match action {
            Action::Page(page)
                if self.selected.is_none() && page < self.pages() && page != self.page =>
            {
                self.page = page
            }
            Action::Reverse if self.selected.is_none() => {
                self.newest_first = !self.newest_first;
                self.page = 0;
            }
            Action::Close if self.selected.is_some() => self.selected = None,
            Action::Step(step @ (-1 | 1)) => {
                let Some(index) = self.selected else {
                    return false;
                };
                let delta = if self.newest_first { step } else { -step };
                let Some(next) = index
                    .checked_add_signed(delta as isize)
                    .filter(|i| *i < self.count())
                else {
                    return false;
                };
                self.selected = Some(next);
            }
            _ => return false,
        }
        self.advance();
        true
    }
}
