use neuromita::finetune::{
    DatasetRevision, DeliveryStatus, FineTuneSettings, ListOutcome, Rating, SampleFilters,
    SampleId, Stats,
};
use std::path::PathBuf;

pub const PAGE_SIZE: usize = 20;
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub filters: SampleFilters,
    pub offset: usize,
}

pub struct SamplePreview {
    pub id: SampleId,
    pub text: String,
    pub truncated: bool,
    pub omitted_parts: usize,
}
pub struct ActiveDataset {
    pub query: Query,
    pub preview: Option<SamplePreview>,
    pub enabled: bool,
    pub directory: PathBuf,
    pub stats: Stats,
    pub clear_revision: Option<DatasetRevision>,
    pub delivery: DeliveryStatus,
    pub samples: ListOutcome,
}
pub struct DatasetView {
    pub config: Option<FineTuneSettings>,
    pub default_directory: PathBuf,
    pub active: Option<ActiveDataset>,
}
#[derive(Debug)]
pub enum Action {
    Refresh,
    Save {
        expected: Option<FineTuneSettings>,
        next: FineTuneSettings,
    },
    Rate {
        directory: PathBuf,
        id: SampleId,
        rating: Rating,
    },
    ReviewClear {
        directory: PathBuf,
    },
    Clear {
        directory: PathBuf,
        revision: DatasetRevision,
    },
    Delete {
        directory: PathBuf,
        id: SampleId,
    },
    Inspect {
        directory: PathBuf,
        id: SampleId,
    },
}
