use neuromita::{
    generation::{
        FallbackPreset, MAX_FALLBACKS, MAX_RESERVE_KEYS, PresetId, PresetResilienceEdit,
        ReserveKeyEdit, SecretKey,
    },
    presentation::{PresetView, ReserveKeyView},
};
use rune::SecretInput;

pub(crate) struct KeyRow {
    pub(crate) id: u64,
    pub(crate) original: Option<ReserveKeyView>,
    pub(crate) value: SecretInput,
}
impl KeyRow {
    pub(crate) fn present(&self) -> bool {
        self.matches_original() || self.value.expose_secret(|value| !value.trim().is_empty())
    }
    fn matches_original(&self) -> bool {
        self.original.as_ref().is_some_and(|old| {
            self.value.expose_secret(|raw| {
                raw.trim() == old.key.as_ref().map(|key| key.expose()).unwrap_or_default()
            })
        })
    }
    fn edit(&self) -> Option<ReserveKeyEdit> {
        self.value.expose_secret(|raw| {
            let value = raw.trim();
            if let Some(old) = &self.original
                && old.key.as_ref().map(|key| key.expose()).unwrap_or_default() == value
            {
                return Some(ReserveKeyEdit::Keep(old.reference.clone()));
            }
            (!value.is_empty()).then(|| ReserveKeyEdit::Replace(SecretKey::new(value)))
        })
    }
}
pub(crate) struct FallbackRow {
    pub(crate) id: u64,
    pub(crate) preset: PresetId,
}
impl FallbackRow {
    fn value(&self) -> FallbackPreset {
        FallbackPreset {
            preset_id: self.preset,
        }
    }
}

#[derive(Default)]
pub(crate) struct ResilienceDraft {
    next: u64,
    keys: Vec<KeyRow>,
    distribute: bool,
    fallbacks: Vec<FallbackRow>,
    open: Option<u64>,
    popup_epoch: u64,
}
impl ResilienceDraft {
    fn next_id(&mut self) -> u64 {
        self.next = self.next.wrapping_add(1);
        self.next
    }
    pub(crate) fn push_key(&mut self, original: Option<ReserveKeyView>) {
        if self.keys.len() >= MAX_RESERVE_KEYS {
            return;
        }
        let id = self.next_id();
        let value = SecretInput::new(
            original
                .as_ref()
                .and_then(|row| row.key.as_ref())
                .map(|key| key.expose())
                .unwrap_or_default(),
        );
        self.keys.push(KeyRow {
            id,
            original,
            value,
        });
    }
    pub(crate) fn push_fallback(&mut self, value: FallbackPreset) {
        if self.fallbacks.len() >= MAX_FALLBACKS {
            return;
        }
        let id = self.next_id();
        self.fallbacks.push(FallbackRow {
            id,
            preset: value.preset_id,
        });
    }
    pub fn load(&mut self, record: Option<&PresetView>) {
        self.keys.clear();
        self.fallbacks.clear();
        self.close_popups();
        self.distribute = record.is_some_and(|r| r.distribute_keys);
        if let Some(record) = record {
            for key in &record.reserve_keys {
                self.push_key(Some(key.clone()));
            }
            for fallback in &record.fallbacks {
                self.push_fallback(fallback.clone());
            }
        }
    }
    pub fn close_popups(&mut self) {
        self.set_open(None);
        for key in &mut self.keys {
            key.value.set_revealed(false);
        }
    }
    fn set_open(&mut self, open: Option<u64>) {
        if self.open != open {
            self.open = open;
            self.popup_epoch = self.popup_epoch.wrapping_add(1);
        }
    }
    pub(crate) fn keys(&self) -> &[KeyRow] {
        &self.keys
    }
    pub(crate) fn fallbacks(&self) -> &[FallbackRow] {
        &self.fallbacks
    }
    pub(crate) fn distribute(&self) -> bool {
        self.distribute
    }
    pub(crate) fn toggle_distribute(&mut self, observed: bool) {
        if self.distribute == observed {
            self.distribute = !observed;
        }
    }
    pub(crate) fn remove_key(&mut self, id: u64) {
        self.keys.retain(|row| row.id != id);
    }
    pub(crate) fn toggle_reveal_all(&mut self) {
        let reveal = !self.keys.iter().all(|row| row.value.is_revealed());
        for row in &mut self.keys {
            row.value.set_revealed(reveal);
        }
    }
    pub(crate) fn popup_epoch(&self) -> u64 {
        self.popup_epoch
    }
    pub(crate) fn open(&self) -> Option<u64> {
        self.open
    }
    pub(crate) fn toggle_popup(&mut self, epoch: u64, id: u64) {
        if self.popup_epoch == epoch && self.fallbacks.iter().any(|r| r.id == id) {
            self.set_open((self.open != Some(id)).then_some(id));
        }
    }
    pub(crate) fn close_popup(&mut self, epoch: u64, id: u64) {
        if self.popup_epoch == epoch && self.open == Some(id) {
            self.set_open(None);
        }
    }
    pub(crate) fn fallback_available(
        &self,
        candidate: &PresetView,
        selected: Option<PresetId>,
        row: Option<u64>,
    ) -> bool {
        candidate.configured
            && Some(candidate.id) != selected
            && !self
                .fallbacks
                .iter()
                .any(|r| Some(r.id) != row && r.preset == candidate.id)
    }
    pub(crate) fn add_fallback(
        &mut self,
        id: PresetId,
        selected: Option<PresetId>,
        catalog: &[PresetView],
    ) {
        if catalog
            .iter()
            .any(|r| r.id == id && self.fallback_available(r, selected, None))
        {
            self.push_fallback(FallbackPreset { preset_id: id });
        }
    }
    pub(crate) fn choose_fallback(
        &mut self,
        epoch: u64,
        row: u64,
        id: PresetId,
        selected: Option<PresetId>,
        catalog: &[PresetView],
    ) {
        if self.popup_epoch != epoch
            || self.open != Some(row)
            || !catalog
                .iter()
                .any(|r| r.id == id && self.fallback_available(r, selected, Some(row)))
        {
            return;
        }
        if let Some(target) = self.fallbacks.iter_mut().find(|r| r.id == row) {
            target.preset = id;
            self.set_open(None);
        }
    }
    pub(crate) fn remove_fallback(&mut self, id: u64) {
        if self.fallbacks.iter().any(|r| r.id == id) {
            self.set_open(None);
            self.fallbacks.retain(|r| r.id != id);
        }
    }
    pub(crate) fn key_mut(&mut self, id: u64) -> Option<&mut KeyRow> {
        self.keys.iter_mut().find(|r| r.id == id)
    }
    pub(crate) fn move_fallback(&mut self, id: u64, step: isize) {
        if let Some(i) = self.fallbacks.iter().position(|r| r.id == id)
            && let Some(n) = i
                .checked_add_signed(step)
                .filter(|n| *n < self.fallbacks.len())
        {
            self.fallbacks.swap(i, n);
        }
    }
    pub(crate) fn values(&self) -> Vec<FallbackPreset> {
        self.fallbacks.iter().map(FallbackRow::value).collect()
    }
    pub(crate) fn keys_dirty(&self, record: &PresetView) -> bool {
        if self.distribute != record.distribute_keys {
            return true;
        }
        let mut keys = self.keys.iter().filter(|row| row.present());
        for old in &record.reserve_keys {
            if !keys.next().is_some_and(|row| {
                row.matches_original()
                    && row
                        .original
                        .as_ref()
                        .is_some_and(|original| original.reference == old.reference)
            }) {
                return true;
            }
        }
        keys.next().is_some()
    }
    pub fn dirty(&self, record: &PresetView) -> bool {
        self.keys_dirty(record) || self.values() != record.fallbacks
    }
    pub fn edit(
        &self,
        selected: Option<PresetId>,
        catalog: Option<&[PresetView]>,
    ) -> Result<PresetResilienceEdit, &'static str> {
        let reserve_keys: Vec<_> = self.keys.iter().filter_map(KeyRow::edit).collect();
        for edit in &reserve_keys {
            if let ReserveKeyEdit::Replace(key) = edit
                && (key.expose().len() > 16384
                    || key
                        .expose()
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control()))
            {
                return Err("reserve key");
            }
        }
        let fallbacks = self.values();
        for (i, f) in fallbacks.iter().enumerate() {
            if Some(f.preset_id) == selected
                || fallbacks[..i].contains(f)
                || !catalog.is_some_and(|items| items.iter().any(|r| r.id == f.preset_id))
            {
                return Err("fallback");
            }
        }
        Ok(PresetResilienceEdit {
            reserve_keys,
            distribute: self.distribute,
            fallbacks,
        })
    }
}
