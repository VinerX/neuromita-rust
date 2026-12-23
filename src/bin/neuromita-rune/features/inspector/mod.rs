//! Inspector snapshot, query, selection and typed receipt owner; no renderer resources.
use super::session::SessionSlot;
use neuromita::{
    character::CharacterId,
    export_publication::ExportPublication,
    presentation::character_inspector::{
        ImageId, InspectorFilter, InspectorKind, InspectorQuery, InspectorRow, InspectorSnapshot,
    },
    request::TimelineFence,
};
use rune::TextEdit;
use std::path::PathBuf;
use uuid::Uuid;

pub const PAGE: usize = 50;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectorEpoch(Uuid, u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    Read,
    Image,
    Export,
    Caption,
}
pub enum Intent {
    Caption(TimelineFence, ImageId, Option<String>),
    Read,
    Image(TimelineFence, ImageId),
    Export(PathBuf, Vec<u8>),
}
pub enum Receipt {
    CaptionSaved,
    Snapshot(Box<InspectorSnapshot>),
    Image(Vec<u8>),
    Exported(ExportPublication),
}
pub enum Effect {
    Reload,
    Ignored,
    Changed,
    ResetPreview,
    Image(Vec<u8>),
    Exported,
}

pub struct InspectorData {
    character: CharacterId,
    session: Uuid,
    generation: u64,
    kind: InspectorKind,
    snapshot: Option<Box<InspectorSnapshot>>,
    pending: Option<(Uuid, Pending)>,
    export_picker: SessionSlot<(InspectorEpoch, Vec<u8>)>,
    error: Option<String>,
    exported: bool,
    query: InspectorQuery,
    filter_text: TextEdit,
    filter_column: usize,
    filter_exact: bool,
    caption: TextEdit,
    search: TextEdit,
    offset: usize,
    selected: Option<usize>,
}
impl InspectorData {
    pub fn new(character: CharacterId, kind: InspectorKind) -> Self {
        Self {
            character,
            session: Uuid::new_v4(),
            generation: 0,
            kind,
            snapshot: None,
            pending: None,
            export_picker: Default::default(),
            error: None,
            exported: false,
            query: Default::default(),
            filter_text: TextEdit::new(""),
            filter_column: 0,
            filter_exact: false,
            caption: TextEdit::new(""),
            search: TextEdit::new(""),
            offset: 0,
            selected: None,
        }
    }
    pub fn character(&self) -> CharacterId {
        self.character
    }
    pub fn epoch(&self) -> InspectorEpoch {
        InspectorEpoch(self.session, self.generation)
    }
    pub fn retire_actions(&mut self) {
        self.export_picker.clear();
        self.generation = self
            .generation
            .checked_add(1)
            .expect("inspector generation exhausted");
    }
    pub fn kind(&self) -> InspectorKind {
        self.kind
    }
    pub fn snapshot(&self) -> Option<&InspectorSnapshot> {
        self.snapshot.as_deref()
    }
    pub fn pending(&self) -> Option<Pending> {
        self.pending.map(|(_, kind)| kind)
    }
    pub fn ready(&self) -> bool {
        self.pending.is_none()
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn exported(&self) -> bool {
        self.exported
    }
    pub fn query(&self) -> &InspectorQuery {
        &self.query
    }
    pub fn rows(&self) -> &[InspectorRow] {
        self.snapshot()
            .map(|s| s.rows(self.kind))
            .unwrap_or_default()
    }
    pub fn indices(&self) -> Vec<usize> {
        self.query.indices(self.rows())
    }
    pub fn filter_text(&self) -> &TextEdit {
        &self.filter_text
    }
    pub fn filter_text_mut(&mut self) -> Option<&mut TextEdit> {
        (self.ready() && self.snapshot.is_some()).then_some(&mut self.filter_text)
    }
    pub fn filter_column(&self) -> usize {
        self.filter_column
    }
    pub fn filter_exact(&self) -> bool {
        self.filter_exact
    }
    pub fn search(&self) -> &TextEdit {
        &self.search
    }
    pub fn search_mut(&mut self) -> Option<&mut TextEdit> {
        (self.ready() && self.snapshot.is_some()).then_some(&mut self.search)
    }
    pub fn offset(&self) -> usize {
        self.offset
    }
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }
    fn reset_selection(&mut self) {
        self.caption = TextEdit::new("");
        self.selected = None;
        self.offset = 0;
        self.retire_actions();
    }
    pub fn select_kind(&mut self, kind: InspectorKind) -> bool {
        if !self.ready() || self.kind == kind {
            return false;
        }
        self.kind = kind;
        self.session = Uuid::new_v4();
        self.query = Default::default();
        self.search.replace_text("");
        self.filter_text.replace_text("");
        self.filter_column = 0;
        self.filter_exact = false;
        self.reset_selection();
        self.error = None;
        self.exported = false;
        true
    }
    pub fn refresh(&mut self) -> bool {
        if !self.ready() {
            return false;
        }
        self.snapshot = None;
        self.session = Uuid::new_v4();
        self.reset_selection();
        true
    }
    pub fn set_filter_column(&mut self, column: usize) {
        if self.ready() && column < 4 {
            self.filter_column = column;
            self.retire_actions();
        }
    }
    pub fn set_filter_exact(&mut self, exact: bool) {
        if self.ready() {
            self.filter_exact = exact;
            self.retire_actions();
        }
    }
    pub fn set_search_column(&mut self, column: Option<usize>) {
        if self.ready() {
            self.query.column = column.filter(|v| *v < 4);
            self.reset_selection();
        }
    }
    pub fn apply_filter(&mut self, revision: u64) -> bool {
        if !self.ready() || self.filter_text.content_revision() != revision {
            return false;
        }
        self.query.filter = Some(InspectorFilter {
            column: self.filter_column,
            text: self.filter_text.text.clone(),
            exact: self.filter_exact,
        });
        self.reset_selection();
        true
    }
    pub fn clear_filter(&mut self, revision: u64) -> bool {
        if !self.ready() || self.filter_text.content_revision() != revision {
            return false;
        }
        self.query.filter = None;
        self.filter_text.replace_text("");
        self.reset_selection();
        true
    }
    pub fn search_changed(&mut self) -> bool {
        if !self.ready() || self.query.text == self.search.text {
            return false;
        }
        self.query.text = self.search.text.clone();
        self.reset_selection();
        true
    }
    pub fn clear_search(&mut self) {
        if self.ready() {
            self.search.replace_text("");
            self.query.text.clear();
            self.reset_selection();
        }
    }
    pub fn toggle_case(&mut self) {
        if self.ready() {
            self.query.case_sensitive = !self.query.case_sensitive;
            self.reset_selection();
        }
    }
    pub fn sort(&mut self, column: usize) {
        if self.ready() && column < 4 {
            self.query.descending =
                self.query.sort_column == Some(column) && !self.query.descending;
            self.query.sort_column = Some(column);
            self.reset_selection();
        }
    }
    pub fn paginate(&mut self, next: bool) -> bool {
        if !self.ready() {
            return false;
        }
        let offset = if next {
            self.offset.saturating_add(PAGE)
        } else {
            self.offset.saturating_sub(PAGE)
        };
        if offset == self.offset || (next && offset >= self.indices().len()) {
            return false;
        }
        self.reset_selection();
        self.offset = offset;
        true
    }
    pub fn select_row(&mut self, index: usize) -> bool {
        if !self.ready()
            || !self
                .indices()
                .into_iter()
                .skip(self.offset)
                .take(PAGE)
                .any(|n| n == index)
        {
            return false;
        }
        let initial = self.rows()[index]
            .record
            .get("image_description")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned();
        self.caption = TextEdit::new(&initial);
        self.selected = Some(index);
        self.error = None;
        self.retire_actions();
        true
    }
    pub fn caption_row(&self) -> Option<&InspectorRow> {
        let snapshot = self.snapshot()?;
        let row = self.rows().get(self.selected?)?;
        (self.kind == InspectorKind::Images
            && snapshot.can_edit_captions
            && row.image.is_some()
            && row.record.get("caption_scope").is_some())
        .then_some(row)
    }
    pub fn caption(&self) -> &TextEdit {
        &self.caption
    }
    pub fn caption_mut(&mut self) -> Option<&mut TextEdit> {
        self.caption_row()?;
        self.ready().then_some(&mut self.caption)
    }
    pub fn caption_intent(&self, reset: bool) -> Option<Intent> {
        if !self.ready() {
            return None;
        }
        let row = self.caption_row()?;
        let text = self.caption.text.trim();
        let value = if reset {
            row.record.get("manual")?;
            None
        } else {
            if text.is_empty()
                || text.chars().count() > neuromita::generation::MAX_CAPTION_CHARS
                || row.record.get("image_description").and_then(|v| v.as_str()) == Some(text)
            {
                return None;
            }
            Some(text.to_owned())
        };
        Some(Intent::Caption(self.snapshot()?.fence, row.image?, value))
    }
    pub fn image_intent(&self) -> Option<Intent> {
        if !self.ready() {
            return None;
        }
        let snapshot = self.snapshot()?;
        let image = snapshot.rows(self.kind).get(self.selected?)?.image?;
        Some(Intent::Image(snapshot.fence, image))
    }
    pub fn export_picker_pending(&self) -> bool {
        !self.export_picker.is_none()
    }
    pub fn begin_export(&mut self) -> Option<Uuid> {
        if !self.ready() || self.export_picker_pending() || self.indices().is_empty() {
            return None;
        }
        let bytes = self.snapshot()?.export(self.kind, &self.query);
        self.retire_actions();
        match bytes {
            Ok(bytes) => self.export_picker.try_open((self.epoch(), bytes)),
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }
    pub fn finish_export(
        &mut self,
        ticket: Uuid,
        result: Result<Option<PathBuf>, String>,
    ) -> Option<Intent> {
        let (epoch, bytes) = self.export_picker.take(ticket)?;
        if self.epoch() != epoch || !self.ready() || self.snapshot.is_none() {
            return None;
        }
        self.retire_actions();
        match result {
            Ok(Some(path)) => Some(Intent::Export(path, bytes)),
            Ok(None) => None,
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }
    pub fn record_request(
        &mut self,
        ticket: Uuid,
        kind: Pending,
        sent: Result<(), String>,
        preserve_notice: bool,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.retire_actions();
        if !preserve_notice {
            self.exported = false;
        }
        self.pending = sent.as_ref().ok().map(|_| (ticket, kind));
        self.error = sent.err();
    }
    pub fn receipt(
        &mut self,
        ticket: Uuid,
        character: CharacterId,
        result: Result<Receipt, String>,
    ) -> Effect {
        if self.character != character || !self.pending.is_some_and(|(id, _)| id == ticket) {
            return Effect::Ignored;
        }
        let (_, pending) = self.pending.take().expect("admitted inspector request");
        self.retire_actions();
        match (pending, result) {
            (Pending::Read, Ok(Receipt::Snapshot(snapshot))) if snapshot.character == character => {
                self.snapshot = Some(snapshot);
                self.reset_selection();
                Effect::ResetPreview
            }
            (Pending::Caption, Ok(Receipt::CaptionSaved)) => {
                self.snapshot = None;
                self.reset_selection();
                Effect::Reload
            }
            (Pending::Image, Ok(Receipt::Image(bytes))) => Effect::Image(bytes),
            (Pending::Export, Ok(Receipt::Exported(ExportPublication::Durable))) => {
                self.exported = true;
                Effect::Exported
            }
            (
                Pending::Export,
                Ok(Receipt::Exported(ExportPublication::PublishedDurabilityUnconfirmed(warning))),
            ) => {
                self.error = Some(warning);
                Effect::Changed
            }
            (_, Err(e)) => {
                self.error = Some(e);
                Effect::Changed
            }
            _ => {
                self.error = Some("Inspector response identity mismatch".into());
                Effect::Changed
            }
        }
    }
}
