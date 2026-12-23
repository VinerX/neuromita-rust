use super::*;
use crate::generation::{
    PresetAssignments, PresetCatalog, PresetCatalogError, PresetCatalogSnapshot,
};

pub(crate) fn catalog_error(error: PresetCatalogError) -> SettingsError {
    match error {
        PresetCatalogError::Conflict { expected, actual } => {
            SettingsError::Conflict { expected, actual }
        }
        PresetCatalogError::Storage(message) => SettingsError::Storage(message),
        other => SettingsError::Validation(other.to_string()),
    }
}

type Reader<T> = Arc<dyn Fn(&PresetAssignments) -> T + Send + Sync>;

#[derive(Clone)]
pub struct CatalogProperty<T> {
    source: watch::Receiver<Arc<PresetCatalogSnapshot>>,
    read: Reader<T>,
    write: Arc<dyn Fn(T) -> Result<(), SettingsError> + Send + Sync>,
}

impl<T> CatalogProperty<T> {
    pub(super) fn new(
        catalog: &PresetCatalog,
        read: impl Fn(&PresetAssignments) -> T + Send + Sync + 'static,
        write: impl Fn(T) -> Result<(), SettingsError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: catalog.observe(),
            read: Arc::new(read),
            write: Arc::new(write),
        }
    }
    pub fn get(&self) -> T {
        (self.read)(&self.source.borrow().assignments)
    }
    pub fn set(&self, value: T) -> Result<(), SettingsError> {
        (self.write)(value)
    }
    pub fn observe(&self) -> CatalogObserver<T> {
        CatalogObserver {
            source: self.source.clone(),
            read: self.read.clone(),
            previous: None,
        }
    }
}

pub struct CatalogObserver<T> {
    source: watch::Receiver<Arc<PresetCatalogSnapshot>>,
    read: Reader<T>,
    previous: Option<T>,
}
impl<T: PartialEq + Clone> CatalogObserver<T> {
    pub async fn next(&mut self) -> Result<T, SettingsError> {
        loop {
            let value = (self.read)(&self.source.borrow_and_update().assignments);
            if self.previous.as_ref() != Some(&value) {
                self.previous = Some(value.clone());
                return Ok(value);
            }
            self.source
                .changed()
                .await
                .map_err(|_| SettingsError::Stopped)?;
        }
    }
}

#[derive(Clone)]
pub struct PresetsSettingsPresenter {
    catalog: Arc<PresetCatalog>,
    pub active: CatalogProperty<Option<PresetId>>,
}

impl PresetsSettingsPresenter {
    pub(super) fn new(catalog: Arc<PresetCatalog>) -> Self {
        let owner = catalog.clone();
        let active = CatalogProperty::new(
            &catalog,
            |routes| routes.active,
            move |id| {
                owner
                    .select_active(None, id)
                    .map(|_| ())
                    .map_err(catalog_error)
            },
        );
        Self { catalog, active }
    }
    pub async fn delete_confirmed(
        &self,
        plan: crate::settings::PresetDeletion,
    ) -> Result<(), String> {
        self.catalog
            .delete_confirmed(plan)
            .map_err(|error| error.to_string())
    }
    pub fn save_vision(&self, revision: u64, id: Option<PresetId>) -> Result<(), SettingsError> {
        self.catalog
            .select_vision(revision, id)
            .map(|_| ())
            .map_err(catalog_error)
    }
    pub async fn save_active(&self, id: PresetId) -> Result<(), SettingsError> {
        self.active.set(Some(id))
    }
}
