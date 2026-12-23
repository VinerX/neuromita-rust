//! Semantic Engine and Sandbox microphone lifetimes, independent of the renderer.
#![cfg(feature = "rune-ui")]
#![allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/engine.rs"]
mod engine;
#[path = "../src/bin/neuromita-rune/features/speech/microphone.rs"]
mod microphone;
use engine::{Cleanup, Maintenance, WorkerStop};
use microphone::{Action, Microphone};
use neuromita::{
    ai_runtime::{
        AiService,
        runtime_status::{LoadedModel, RuntimePhase, ServiceRuntimeStatus},
    },
    audio::controller::SpeechSessionPhase as Phase,
    settings::InstalledWorkerReference,
};
use uuid::Uuid;

#[test]
fn cleanup_reopened_review_and_foreign_receipts_are_rejected() {
    let mut cleanup = Cleanup::default();
    assert!(cleanup.review(cleanup.generation()));
    let old = cleanup.generation();
    cleanup.close_confirmation();
    assert!(cleanup.review(cleanup.generation()));
    assert!(!cleanup.can_submit(old));
    let first = Uuid::new_v4();
    assert!(cleanup.submitted(cleanup.generation(), first, Ok(())));
    cleanup.close_confirmation();
    assert!(cleanup.running());
    assert!(cleanup.finish(first, Ok(2)));
    assert!(cleanup.review(cleanup.generation()));
    let second = Uuid::new_v4();
    assert!(cleanup.submitted(cleanup.generation(), second, Ok(())));
    assert!(!cleanup.finish(first, Err("late".into())));
    assert_eq!(cleanup.phase(), &Maintenance::Running(second));
    cleanup.interrupted("disconnected");
    assert!(!cleanup.finish(second, Ok(0)));
    assert_eq!(
        cleanup.phase(),
        &Maintenance::Finished(Err("disconnected".into()))
    );
}

#[test]
fn cleanup_failed_admission_does_not_leave_running_ticket() {
    let mut cleanup = Cleanup::default();
    assert!(cleanup.review(0));
    let ticket = Uuid::new_v4();
    assert!(cleanup.submitted(cleanup.generation(), ticket, Err("full".into())));
    assert!(!cleanup.running());
    assert!(!cleanup.finish(ticket, Ok(0)));
    assert!(cleanup.review(cleanup.generation()));
    assert!(cleanup.cancel(cleanup.generation()));
    assert_eq!(cleanup.phase(), &Maintenance::Idle);
}

#[test]
fn microphone_action_and_generation_cannot_reverse_or_replay() {
    let mut mic = Microphone::default();
    let old = mic.binding(&Phase::Stopped, true).unwrap();
    assert_eq!(old.action, Action::StartStopped);
    assert!(!mic.admits(old, &Phase::Listening, true));
    mic.invalidate();
    mic.invalidate();
    assert!(!mic.admits(old, &Phase::Stopped, true));
    let current = mic.binding(&Phase::Stopped, true).unwrap();
    let first = Uuid::new_v4();
    assert!(mic.submitted(current, first, &Phase::Stopped, true));
    assert!(mic.binding(&Phase::Listening, true).is_none());
    assert!(!mic.finish(Uuid::new_v4()));
    assert!(mic.finish(first));
    let stop = mic.binding(&Phase::Listening, false).unwrap();
    assert_eq!(stop.action, Action::StopListening);
    let second = Uuid::new_v4();
    assert!(mic.submitted(stop, second, &Phase::Listening, false));
    assert!(!mic.finish(first));
    mic.retire();
    assert!(!mic.finish(second));
    assert!(mic.binding(&Phase::Stopped, false).is_none());
    assert_eq!(
        mic.binding(&Phase::Failed, true).unwrap().action,
        Action::StartFailed
    );
}

#[test]
fn stop_binding_requires_exact_running_worker_generation_and_receipt() {
    let model = InstalledWorkerReference {
        model_id: "fixture".into(),
        package_id: "silero-tts".into(),
    };
    let generation = Uuid::new_v4();
    let mut status = ServiceRuntimeStatus {
        phase: RuntimePhase::ModelReady,
        generation: Some(generation),
        active_model: Some(LoadedModel {
            plugin_id: model.model_id.clone(),
            asset_revision: Some(model.package_id.clone()),
        }),
        ..Default::default()
    };
    let old = WorkerStop::from_status(AiService::Tts, &model, &status).unwrap();
    assert_eq!(old.generation, generation);
    status.generation = Some(Uuid::new_v4());
    assert_ne!(
        WorkerStop::from_status(AiService::Tts, &model, &status),
        Some(old)
    );
    status.generation = None;
    assert!(WorkerStop::from_status(AiService::Tts, &model, &status).is_none());
    status.generation = Some(generation);
    status.active_model.as_mut().unwrap().asset_revision = Some("other-package".into());
    assert!(WorkerStop::from_status(AiService::Tts, &model, &status).is_none());
    status.active_model.as_mut().unwrap().asset_revision = Some(model.package_id.clone());
    status.phase = RuntimePhase::Failed;
    assert!(WorkerStop::from_status(AiService::Tts, &model, &status).is_none());
}

#[tokio::test]
async fn real_presenter_rejects_stale_selection_and_wrong_capture_phase() {
    use neuromita::{
        app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
        character::CharacterId,
        generation::{
            GenerationPreset, ProviderTemplate, ResponseGenerator,
            gemini::{GeminiTemplate, GenerationSettings},
        },
    };
    use std::{num::NonZeroUsize, time::Duration};
    let preset = GenerationPreset::new(ProviderTemplate::Gemini(
        GeminiTemplate::new(
            "http://127.0.0.1:1/v1beta/",
            "test-model",
            "unused-key",
            GenerationSettings::new(0.7, 128, Duration::from_secs(5)).unwrap(),
        )
        .unwrap(),
    ));
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset,
        ResponseGenerator::new(Vec::new()).unwrap(),
        RuntimeLimits {
            request_queue: NonZeroUsize::new(4).unwrap(),
            discovery_buffer: NonZeroUsize::new(16).unwrap(),
            character_commands: NonZeroUsize::new(16).unwrap(),
            presenter_updates: NonZeroUsize::new(16).unwrap(),
            retained_finished: NonZeroUsize::new(4).unwrap(),
        },
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let presenter = app.presenter();
    let old = presenter.selection.snapshot();
    let retired_session = presenter.speech.observation().stamp();
    let current = presenter
        .selection
        .select(old, CharacterId::Kind)
        .await
        .unwrap();
    let session = presenter.speech.observation().stamp();
    assert_ne!(old, current);
    assert_ne!(retired_session.generation, session.generation);
    assert_eq!(
        presenter
            .selection
            .set_vad_capture_at(old, retired_session, true)
            .await
            .unwrap_err(),
        "chat selection revision conflict"
    );
    assert_eq!(
        presenter
            .selection
            .set_vad_capture_at(current, session, false)
            .await
            .unwrap_err(),
        "speech session phase conflict"
    );
    assert_eq!(
        presenter
            .selection
            .set_vad_capture_at(current, retired_session, true)
            .await
            .unwrap_err(),
        "speech session identity conflict"
    );
    assert_eq!(
        presenter
            .selection
            .begin_speech_hold(current, retired_session, Uuid::new_v4())
            .await
            .unwrap_err(),
        "speech session identity conflict"
    );
    assert_eq!(presenter.selection.snapshot(), current);
    assert_eq!(presenter.speech.observation().stamp(), session);
    app.shutdown().await.unwrap();
}

#[test]
fn recovery_projection_does_not_infer_attempts_or_observe_invisible_generations() {
    use engine::WorkerDiagnostics;
    use neuromita::ai_runtime::runtime_status::RecoveryAttempts;
    let mut status = ServiceRuntimeStatus {
        phase: RuntimePhase::Failed,
        last_error: Some("worker failure".into()),
        pending_model: Some("candidate".into()),
        ..Default::default()
    };
    assert!(WorkerDiagnostics::project(Some(&status)).recovery.is_none());
    assert_eq!(
        WorkerDiagnostics::project(Some(&status)).error,
        Some("worker failure")
    );
    status.recovery = Some(RecoveryAttempts {
        generation: Uuid::new_v4(),
        attempted: 1,
        maximum: 2,
        exhausted: false,
    });
    let mut next = status.clone();
    next.generation = Some(Uuid::new_v4());
    next.recovery.as_mut().unwrap().generation = Uuid::new_v4();
    assert_eq!(
        WorkerDiagnostics::project(Some(&status)),
        WorkerDiagnostics::project(Some(&next))
    );
    let recovery = next.recovery.as_mut().unwrap();
    recovery.attempted = 2;
    recovery.exhausted = true;
    assert_ne!(
        WorkerDiagnostics::project(Some(&status)),
        WorkerDiagnostics::project(Some(&next))
    );
    assert_eq!(
        WorkerDiagnostics::project(Some(&next)).pending,
        Some("candidate")
    );
    assert_eq!(
        WorkerDiagnostics::project(Some(&next)).error,
        Some("worker failure")
    );
}
