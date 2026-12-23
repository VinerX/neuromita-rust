use super::super::{features::engine::WorkerDiagnostics, state::State, strings as tr, theme::*};
use rune::El;

pub(in crate::desktop) fn lines(
    s: &State,
    key: &str,
    diagnostics: WorkerDiagnostics<'_>,
) -> Vec<El> {
    let mut result = Vec::new();
    if let Some(model) = diagnostics.pending {
        result.push(
            label(
                s.t(tr::worker_pending_model().arg("model", model)),
                12.0,
                400.0,
                MUTED,
            )
            .key(format!("{key}-pending"))
            .wrap(),
        );
    }
    if let Some(error) = diagnostics.error {
        result.push(
            label(error, 12.0, 400.0, SETTINGS_WARNING)
                .key(format!("{key}-error"))
                .wrap(),
        );
    }
    if let Some(recovery) = diagnostics.recovery {
        let text = if recovery.exhausted {
            tr::worker_recovery_exhausted()
        } else {
            tr::worker_recovery_progress()
        };
        result.push(
            label(
                s.t(text
                    .arg("attempted", recovery.attempted.to_string())
                    .arg("maximum", recovery.maximum.to_string())),
                12.0,
                400.0,
                if recovery.exhausted { DANGER } else { MUTED },
            )
            .key(format!("{key}-recovery"))
            .wrap(),
        );
    }
    result
}
