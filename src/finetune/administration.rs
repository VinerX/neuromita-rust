use std::path::Path;

use super::*;

/// Administration authority over one running collector, without capture admission
/// or access to the underlying writable store.
#[derive(Clone)]
pub struct DatasetAdministration {
    collector: FineTuneCollector,
}

pub struct DatasetPage {
    pub offset: usize,
    pub enabled: bool,
    pub stats: Stats,
    pub delivery: DeliveryStatus,
    pub samples: ListOutcome,
    pub clear_revision: Option<DatasetRevision>,
}

impl DatasetAdministration {
    pub(super) fn new(collector: FineTuneCollector) -> Self {
        Self { collector }
    }

    pub fn data_dir(&self) -> &Path {
        self.collector.data_dir()
    }

    fn live_status(&self) -> Result<DeliveryStatus, FineTuneError> {
        let status = self.collector.delivery_status();
        if status.closed {
            return Err(FineTuneError::CollectorStopped);
        }
        Ok(status)
    }

    fn require_idle(&self) -> Result<(), FineTuneError> {
        let status = self.live_status()?;
        if self.collector.enabled() || status.pending != 0 {
            return Err(FineTuneError::CollectorActive);
        }
        Ok(())
    }

    pub fn page(
        &self,
        filters: &SampleFilters,
        mut offset: usize,
        limit: usize,
        review_clear: bool,
    ) -> Result<DatasetPage, FineTuneError> {
        self.live_status()?;
        let store = self.collector.store();
        let mut samples = store.list_page(filters, offset, limit)?;
        if limit > 0 && offset > 0 && samples.rows.is_empty() {
            offset = samples.matched.saturating_sub(1) / limit * limit;
            samples = store.list_page(filters, offset, limit)?;
        }
        let (stats, clear_revision) = if review_clear {
            self.require_idle()?;
            let (stats, revision) = store.clear_snapshot()?;
            (stats, Some(revision))
        } else {
            (store.stats()?, None)
        };
        Ok(DatasetPage {
            offset,
            enabled: self.collector.enabled(),
            stats,
            delivery: self.live_status()?,
            samples,
            clear_revision,
        })
    }

    pub fn inspect(&self, id: SampleId) -> Result<FineTuneSample, FineTuneError> {
        self.live_status()?;
        self.collector.store().read_sample(id)
    }

    pub fn rate(&self, id: SampleId, rating: Rating) -> Result<RatingUpdate, FineTuneError> {
        self.live_status()?;
        self.collector.store().set_rating(id, rating)
    }

    pub fn delete_sample(
        &self,
        id: SampleId,
        confirmation: ClearConfirmation,
    ) -> Result<(), FineTuneError> {
        self.require_idle()?;
        self.collector.store().delete_sample(id, confirmation)
    }

    pub fn clear_reviewed(
        &self,
        revision: &DatasetRevision,
        confirmation: ClearConfirmation,
    ) -> Result<ClearOutcome, FineTuneError> {
        self.require_idle()?;
        self.collector
            .store()
            .clear_reviewed(revision, confirmation)
    }

    pub fn export(
        &self,
        filters: &SampleFilters,
        format: ExportFormat,
        path: &Path,
    ) -> Result<ExportReport, FineTuneError> {
        self.live_status()?;
        self.collector.store().export(filters, format, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, sync::Barrier};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("dataset-review-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }
        fn store(&self) -> FineTuneStore {
            FineTuneStore::open(self.0.clone()).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn sample(text: &str) -> FineTuneSample {
        FineTuneSample::new(UtcTimestamp::now(), "Crazy", None, vec![], text)
    }
    fn append(store: &FineTuneStore, sample: &FineTuneSample) {
        store
            .append_sample(sample, Retention::Unlimited)
            .unwrap()
            .retention
            .unwrap();
    }

    #[test]
    fn clear_rejects_same_count_replacement_and_late_append() {
        let root = Fixture::new();
        let store = root.store();
        let writer = root.store();
        let reviewed = sample("reviewed");
        let unseen = sample("unreviewed");
        append(&store, &reviewed);
        let (stats, revision) = store.clear_snapshot().unwrap();
        assert_eq!(stats.total, 1);
        writer
            .delete_sample(reviewed.id, ClearConfirmation::confirmed())
            .unwrap();
        append(&writer, &unseen);
        assert_eq!(store.stats().unwrap().total, stats.total);
        assert!(matches!(
            store.clear_reviewed(&revision, ClearConfirmation::confirmed()),
            Err(FineTuneError::DatasetChanged)
        ));
        assert!(store.read_sample(unseen.id).is_ok());

        let (_, revision) = store.clear_snapshot().unwrap();
        let later = sample("late arrival");
        append(&writer, &later);
        assert!(matches!(
            store.clear_reviewed(&revision, ClearConfirmation::confirmed()),
            Err(FineTuneError::DatasetChanged)
        ));
        assert!(store.read_sample(later.id).is_ok());
        let (stats, revision) = store.clear_snapshot().unwrap();
        assert_eq!(stats.total, 2);
        assert!(
            store
                .clear_reviewed(&revision, ClearConfirmation::confirmed())
                .unwrap()
                .failures
                .is_empty()
        );
        assert_eq!(store.stats().unwrap().total, 0);
    }

    #[test]
    fn clear_review_covers_ratings_outcomes_and_store_identity() {
        let root = Fixture::new();
        let foreign = Fixture::new();
        let store = root.store();
        let writer = root.store();
        let other = foreign.store();
        let sample = sample("same content");
        append(&store, &sample);
        append(&other, &sample);
        let (_, revision) = store.clear_snapshot().unwrap();
        assert!(matches!(
            other.clear_reviewed(&revision, ClearConfirmation::confirmed()),
            Err(FineTuneError::DatasetChanged)
        ));
        assert!(matches!(
            writer.clear_reviewed(&revision, ClearConfirmation::confirmed()),
            Err(FineTuneError::DatasetChanged)
        ));
        writer.set_rating(sample.id, Rating::Positive).unwrap();
        assert!(matches!(
            store.clear_reviewed(&revision, ClearConfirmation::confirmed()),
            Err(FineTuneError::DatasetChanged)
        ));
        let (_, revision) = store.clear_snapshot().unwrap();
        writer
            .append_outcome(&OutcomeRecord {
                sample_id: sample.id,
                request_id: None,
                accepted_event_id: None,
                outcome: SampleOutcome::Accepted,
                recorded_at: UtcTimestamp::now(),
            })
            .unwrap();
        assert!(matches!(
            store.clear_reviewed(&revision, ClearConfirmation::confirmed()),
            Err(FineTuneError::DatasetChanged)
        ));
        assert_eq!(store.stats().unwrap().accepted, 1);
        assert_eq!(store.stats().unwrap().rated, 1);
    }

    #[test]
    fn clear_and_independent_writer_linearize_without_deleting_unreviewed_data() {
        for _ in 0..12 {
            let root = Fixture::new();
            let store = root.store();
            let writer = root.store();
            let reviewed = sample("reviewed");
            let later = sample("late arrival");
            append(&store, &reviewed);
            let (_, revision) = store.clear_snapshot().unwrap();
            let barrier = Barrier::new(2);
            let result = std::thread::scope(|scope| {
                let clear = scope.spawn(|| {
                    barrier.wait();
                    store.clear_reviewed(&revision, ClearConfirmation::confirmed())
                });
                let append_task = scope.spawn(|| {
                    barrier.wait();
                    append(&writer, &later);
                });
                append_task.join().unwrap();
                clear.join().unwrap()
            });
            assert!(store.read_sample(later.id).is_ok());
            match result {
                Ok(outcome) => {
                    assert!(outcome.failures.is_empty());
                    assert_eq!(store.stats().unwrap().total, 1);
                }
                Err(FineTuneError::DatasetChanged) => {
                    assert_eq!(store.stats().unwrap().total, 2);
                    assert!(store.read_sample(reviewed.id).is_ok());
                }
                Err(error) => panic!("unexpected clear result: {error}"),
            }
        }
    }

    #[test]
    fn administration_only_reviews_idle_live_collector() {
        let root = Fixture::new();
        let enabled = FineTuneCollector::from_settings(
            &FineTuneSettings::new(root.0.clone(), true, Retention::Unlimited).unwrap(),
        )
        .unwrap();
        let store = root.store();
        let sample = sample("fixture");
        append(&store, &sample);
        let admin = enabled.administration();
        assert!(
            admin
                .page(&Default::default(), 0, 20, false)
                .unwrap()
                .clear_revision
                .is_none()
        );
        assert!(matches!(
            admin.page(&Default::default(), 0, 20, true),
            Err(FineTuneError::CollectorActive)
        ));
        assert!(matches!(
            admin.delete_sample(sample.id, ClearConfirmation::confirmed()),
            Err(FineTuneError::CollectorActive)
        ));
        enabled.stop_delivery();
        assert!(matches!(
            admin.inspect(sample.id),
            Err(FineTuneError::CollectorStopped)
        ));
        drop(admin);
        drop(enabled);
        let disabled = FineTuneCollector::from_settings(
            &FineTuneSettings::new(root.0.clone(), false, Retention::Unlimited).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            disabled.enqueue_outcome(
                sample.id,
                crate::identity::RequestId(uuid::Uuid::new_v4()),
                None,
                SampleOutcome::Accepted
            ),
            Err(FineTuneError::CollectorDisabled)
        ));
        let admin = disabled.administration();
        let reviewed = admin.page(&Default::default(), 0, 20, true).unwrap();
        assert_eq!(reviewed.stats.total, 1);
        assert!(
            admin
                .clear_reviewed(
                    &reviewed.clear_revision.unwrap(),
                    ClearConfirmation::confirmed()
                )
                .unwrap()
                .failures
                .is_empty()
        );
        assert_eq!(store.stats().unwrap().total, 0);
    }
}
