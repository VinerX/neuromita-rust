//! Source permissions for provider-bound snapshots, including historical attachments.
use crate::{
    settings::CaptureSettings,
    timeline::{camera_observation::CameraMode, domain::ProjectedMessage},
    vision::VisualSource,
};

pub(super) fn allowed(
    admitted: &CaptureSettings,
    current: Option<&CaptureSettings>,
    message: &ProjectedMessage,
) -> bool {
    let provenance = message.fields.get("provenance");
    let source = provenance
        .and_then(|value| value.get("source"))
        .or_else(|| message.fields.get("image_source"));
    let mode = provenance.and_then(|value| value.get("mode"));
    let Some(source) = source else {
        // Plain file attachments before visual provenance had no source field.
        return provenance.is_none()
            && message.kind == crate::timeline::domain::EventKind::PlayerMessage;
    };
    let Ok(source) = serde_json::from_value(source.clone()) else {
        return false;
    };
    let mode = mode.and_then(|value| serde_json::from_value(value.clone()).ok());
    permitted_at_dispatch(admitted, current, source, mode)
}

fn permitted_at_dispatch(
    admitted: &CaptureSettings,
    current: Option<&CaptureSettings>,
    source: VisualSource,
    mode: Option<CameraMode>,
) -> bool {
    permits(admitted, source, mode)
        && current.is_some_and(|settings| permits(settings, source, mode))
}

fn permits(settings: &CaptureSettings, source: VisualSource, mode: Option<CameraMode>) -> bool {
    match source {
        VisualSource::File => true,
        VisualSource::Screen => settings.screen_allowed,
        VisualSource::Webcam => settings.webcam_allowed,
        VisualSource::Easel | VisualSource::TvObserver => settings.game_images_allowed,
        VisualSource::MitaCamera => {
            let camera = settings.effective_game_camera();
            camera.enabled
                && match mode {
                    Some(CameraMode::Continuous) => camera.continuous,
                    Some(CameraMode::OnDemand) => camera.on_demand,
                    None => camera.continuous && camera.on_demand,
                }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_turn_needs_consent_at_admission_and_at_dispatch() {
        let mut yes = crate::settings::AppSettings::initial_profile().capture;
        yes.game_images_allowed = true;
        yes.game_camera.enabled = true;
        yes.game_camera.on_demand = true;
        let mut no = yes.clone();
        no.game_camera.on_demand = false;
        let allowed = |start, now| {
            permitted_at_dispatch(
                start,
                now,
                VisualSource::MitaCamera,
                Some(CameraMode::OnDemand),
            )
        };
        assert!(allowed(&yes, Some(&yes)));
        assert!(!allowed(&yes, Some(&no)));
        assert!(!allowed(&no, Some(&yes)));
        assert!(!allowed(&yes, None));
    }

    #[test]
    fn history_permissions_preserve_files_and_separate_each_capture_source() {
        let mut settings = crate::settings::AppSettings::initial_profile().capture;
        settings.screen_allowed = false;
        settings.webcam_allowed = false;
        settings.game_images_allowed = false;
        settings.game_camera.enabled = true;
        settings.game_camera.continuous = true;
        settings.game_camera.on_demand = true;
        assert!(permits(&settings, VisualSource::File, None));
        for source in [
            VisualSource::Screen,
            VisualSource::Webcam,
            VisualSource::Easel,
            VisualSource::TvObserver,
            VisualSource::MitaCamera,
        ] {
            assert!(!permits(&settings, source, None));
        }
        settings.screen_allowed = true;
        assert!(permits(&settings, VisualSource::Screen, None));
        assert!(!permits(&settings, VisualSource::Webcam, None));
        settings.game_images_allowed = true;
        settings.game_camera.continuous = false;
        assert!(permits(&settings, VisualSource::TvObserver, None));
        assert!(permits(
            &settings,
            VisualSource::MitaCamera,
            Some(CameraMode::OnDemand)
        ));
        assert!(!permits(&settings, VisualSource::MitaCamera, None));
        assert!(!permits(
            &settings,
            VisualSource::MitaCamera,
            Some(CameraMode::Continuous)
        ));
    }
}
