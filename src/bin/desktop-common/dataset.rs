//! Dataset administration over the existing live collector and its startup configuration.
#[cfg(test)]
use neuromita::finetune::Rating;
use neuromita::finetune::{ClearConfirmation, DatasetAdministration, FineTuneSettings};
use std::path::Path;

use super::contracts::dataset::*;

impl SamplePreview {
    fn new(sample: &neuromita::finetune::FineTuneSample) -> Self {
        use std::fmt::Write;
        let mut text = format!(
            "{} · {} · {}\n{}\n\n",
            sample.character_id,
            sample.model.as_deref().unwrap_or("—"),
            sample.timestamp.to_rfc3339(),
            sample.id
        );
        let mut omitted_parts = 0;
        for message in &sample.messages {
            let flattened = message.content.flatten();
            omitted_parts += flattened.dropped_parts;
            let _ = writeln!(text, "[{}]\n{}\n", message.role.as_str(), flattened.text);
        }
        let _ = writeln!(text, "[response]\n{}", sample.response);
        let truncated = text.len() > 64 * 1024;
        if truncated {
            let mut end = 64 * 1024;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        Self {
            id: sample.id,
            text,
            truncated,
            omitted_parts,
        }
    }
}

pub fn execute(
    profile: &Path,
    collector: Option<&DatasetAdministration>,
    action: Action,
    mut query: Query,
) -> Result<Box<DatasetView>, String> {
    let path = profile.join("finetune.json");
    let mut preview = None;
    let mut review_clear = false;
    match action {
        Action::Refresh => {}
        Action::Save { expected, next } => {
            next.save_if_current(&path, expected.as_ref())
                .map_err(|e| e.to_string())?;
        }
        Action::Rate {
            directory,
            id,
            rating,
        } => {
            let owner = collector
                .filter(|o| o.data_dir() == directory)
                .ok_or("The active collector changed")?;
            owner.rate(id, rating).map_err(|e| e.to_string())?;
        }
        Action::Inspect { directory, id } => {
            let owner = collector
                .filter(|o| o.data_dir() == directory)
                .ok_or("The active collector changed")?;
            preview = Some(SamplePreview::new(
                &owner.inspect(id).map_err(|e| e.to_string())?,
            ));
        }
        Action::Delete { directory, id } => {
            let owner = collector
                .filter(|o| o.data_dir() == directory)
                .ok_or("The active collector changed")?;
            owner
                .delete_sample(id, ClearConfirmation::confirmed())
                .map_err(|e| e.to_string())?;
        }
        Action::ReviewClear { directory } => {
            collector
                .filter(|o| o.data_dir() == directory)
                .ok_or("The active collector changed")?;
            review_clear = true;
        }
        Action::Clear {
            directory,
            revision,
        } => {
            let owner = collector
                .filter(|o| o.data_dir() == directory)
                .ok_or("The active collector changed")?;
            let result = owner
                .clear_reviewed(&revision, ClearConfirmation::confirmed())
                .map_err(|e| e.to_string())?;
            if !result.failures.is_empty() {
                return Err(result
                    .failures
                    .iter()
                    .map(|f| format!("{}: {}", f.path.display(), f.message))
                    .collect::<Vec<_>>()
                    .join("\n"));
            }
        }
    }
    let config = FineTuneSettings::load_optional(&path).map_err(|e| e.to_string())?;
    let active = collector
        .map(|o| -> Result<ActiveDataset, String> {
            let page = o
                .page(&query.filters, query.offset, PAGE_SIZE, review_clear)
                .map_err(|e| e.to_string())?;
            query.offset = page.offset;
            Ok(ActiveDataset {
                query,
                preview,
                enabled: page.enabled,
                directory: o.data_dir().to_owned(),
                stats: page.stats,
                clear_revision: page.clear_revision,
                delivery: page.delivery,
                samples: page.samples,
            })
        })
        .transpose()?;
    Ok(Box::new(DatasetView {
        config,
        default_directory: profile.join("datasets"),
        active,
    }))
}

pub(super) struct DatasetJobs {
    profile: std::path::PathBuf,
    tasks: super::receipt_task::ReceiptTask<super::contracts::DatasetOperation>,
}

impl DatasetJobs {
    pub(super) fn new(profile: &Path) -> Self {
        Self {
            profile: profile.to_owned(),
            tasks: super::receipt_task::ReceiptTask::new(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.tasks.busy()
    }

    pub(super) async fn complete(&mut self) -> Option<super::contracts::Update> {
        self.tasks.complete().await
    }

    pub(super) fn query(
        &mut self,
        ticket: uuid::Uuid,
        owner: Option<DatasetAdministration>,
        action: Action,
        query: Query,
    ) -> Option<super::contracts::Update> {
        use super::contracts::{DatasetOperation, Update};
        let profile = self.profile.clone();
        self.tasks
            .start(DatasetOperation::Query(ticket), async move {
                let result = tokio::task::spawn_blocking(move || {
                    execute(&profile, owner.as_ref(), action, query)
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                Update::Dataset(ticket, result)
            })
    }

    pub(super) fn export(
        &mut self,
        ticket: uuid::Uuid,
        owner: Option<DatasetAdministration>,
        format: neuromita::finetune::ExportFormat,
        path: std::path::PathBuf,
        directory: std::path::PathBuf,
        filters: neuromita::finetune::SampleFilters,
    ) -> Option<super::contracts::Update> {
        use super::contracts::{DatasetOperation, Update};
        self.tasks
            .start(DatasetOperation::Export(ticket), async move {
                let result = tokio::task::spawn_blocking(move || {
                    let owner = owner
                        .filter(|o| o.data_dir() == directory)
                        .ok_or("The active collector changed")?;
                    owner
                        .export(&filters, format, &path)
                        .map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                Update::DatasetExported(ticket, result)
            })
    }

    pub(super) async fn shutdown(
        &mut self,
        grace: std::time::Duration,
        publish: &impl Fn(super::contracts::Update),
    ) {
        self.tasks.shutdown(grace, publish).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::finetune::{
        ExportFormat, FineTuneCollector, FineTuneSample, FineTuneStore, MessageRole, Retention,
        SampleMessage, UtcTimestamp,
    };
    #[tokio::test]
    async fn dataset_jobs_drain_admitted_work_without_stealing_receipt() {
        use super::super::contracts::Update;
        let root = std::env::temp_dir().join(format!("dataset-jobs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let mut jobs = DatasetJobs::new(&root);
        let first = uuid::Uuid::new_v4();
        let other = uuid::Uuid::new_v4();
        let config =
            FineTuneSettings::new(root.join("records"), false, Retention::Unlimited).unwrap();
        assert!(
            jobs.query(
                first,
                None,
                Action::Save {
                    expected: None,
                    next: config.clone()
                },
                Query::default()
            )
            .is_none()
        );
        assert!(
            jobs.query(first, None, Action::Refresh, Query::default())
                .is_none()
        );
        assert!(
            matches!(jobs.export(other, None, ExportFormat::ShareGpt, root.join("out.jsonl"), root.join("records"), Default::default()), Some(Update::DatasetExported(id, Err(_))) if id == other)
        );
        let receipts = std::cell::RefCell::new(Vec::new());
        jobs.shutdown(std::time::Duration::from_secs(5), &|u| {
            receipts.borrow_mut().push(u)
        })
        .await;
        assert!(
            matches!(receipts.borrow().as_slice(), [Update::Dataset(id, Ok(_))] if *id == first)
        );
        assert!(!jobs.busy());
        assert_eq!(
            FineTuneSettings::load(&root.join("finetune.json")).unwrap(),
            config
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn configuration_and_active_collector_operations() {
        let root = std::env::temp_dir().join(format!("rune-dataset-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let directory = root.join("records");
        let config = FineTuneSettings::new(directory.clone(), false, Retention::Unlimited).unwrap();
        assert!(
            execute(&root, None, Action::Refresh, Query::default())
                .unwrap()
                .config
                .is_none()
        );
        let saved = execute(
            &root,
            None,
            Action::Save {
                expected: None,
                next: config.clone(),
            },
            Query::default(),
        )
        .unwrap();
        assert_eq!(saved.config, Some(config.clone()));
        assert!(saved.active.is_none());
        assert!(
            execute(
                &root,
                None,
                Action::Save {
                    expected: None,
                    next: config.clone()
                },
                Query::default()
            )
            .is_err()
        );
        let collector = FineTuneCollector::from_settings(&config).unwrap();
        let admin = collector.administration();
        let sample = FineTuneSample::new(
            UtcTimestamp::now(),
            "Crazy",
            Some("fixture".into()),
            vec![SampleMessage::text(MessageRole::User, "input")],
            "output",
        );
        FineTuneStore::open(directory.clone())
            .unwrap()
            .append_sample(&sample, Retention::Unlimited)
            .unwrap();
        let view = execute(&root, Some(&admin), Action::Refresh, Query::default())
            .unwrap()
            .active
            .unwrap();
        assert_eq!(view.stats.total, 1);
        assert!(view.clear_revision.is_none());
        let review = execute(
            &root,
            Some(&admin),
            Action::ReviewClear {
                directory: directory.clone(),
            },
            Query::default(),
        )
        .unwrap()
        .active
        .unwrap();
        let rated = execute(
            &root,
            Some(&admin),
            Action::Rate {
                directory: directory.clone(),
                id: sample.id,
                rating: Rating::Positive,
            },
            Query::default(),
        )
        .unwrap()
        .active
        .unwrap();
        assert_eq!(rated.stats.rated, 1);
        let output = root.join("export.jsonl");
        assert_eq!(
            admin
                .export(&Default::default(), ExportFormat::ShareGpt, &output)
                .unwrap()
                .written,
            1
        );
        assert!(
            execute(
                &root,
                Some(&admin),
                Action::Clear {
                    directory: directory.clone(),
                    revision: review.clear_revision.unwrap()
                },
                Query::default()
            )
            .is_err()
        );
        let review = execute(
            &root,
            Some(&admin),
            Action::ReviewClear {
                directory: directory.clone(),
            },
            Query::default(),
        )
        .unwrap()
        .active
        .unwrap();
        assert_eq!(
            execute(
                &root,
                Some(&admin),
                Action::Clear {
                    directory,
                    revision: review.clear_revision.unwrap()
                },
                Query::default()
            )
            .unwrap()
            .active
            .unwrap()
            .stats
            .total,
            0
        );
        drop(admin);
        drop(collector);
        std::fs::remove_dir_all(root).unwrap();
    }
}
