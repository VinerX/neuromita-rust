use crate::request::{ProcessingStage, RequestOutcome, RequestSnapshot, RequestState};
use serde_json::{Value, json};

pub(crate) fn status_with_audio(snapshot: &RequestSnapshot, include_audio: bool) -> Value {
    let mut message = json!({"type":"request_status","request_id":snapshot.metadata.id.0,"character":snapshot.metadata.character_id.to_string(),"revision":snapshot.revision,"can_cancel":snapshot.can_cancel()});
    message["dataset_sample_id"] = json!(snapshot.dataset.sample_id);
    if let Some(warning) = &snapshot.dataset.warning {
        message["dataset_warning"] = json!(warning);
    }
    match &snapshot.state {
        RequestState::Pending => message["state"] = json!("pending"),
        RequestState::Processing(stage) => {
            message["state"] = json!("processing");
            match stage {
                ProcessingStage::GeneratingText => message["stage"] = json!("text"),
                ProcessingStage::TextReady { .. } => message["stage"] = json!("text_ready"),
                ProcessingStage::GeneratingVoice { .. } => message["stage"] = json!("voice"),
                ProcessingStage::Accepting { .. } => message["stage"] = json!("accepting"),
            }
            if let Some((event_id, text)) = snapshot.accepted_reply() {
                message["text"] = json!(text);
                message["event_id"] = json!(event_id);
                message["provisional"] = json!(false);
                message["cancel_scope"] = json!("voice");
            } else {
                if let Some(text) = snapshot.provisional_text() {
                    message["text"] = json!(text);
                    message["provisional"] = json!(true);
                }
                if let Some(partial) = &snapshot.streamed_json {
                    message["streamed_bytes"] = json!(partial.len());
                    if let Some(text) = &snapshot.streamed_text {
                        message["preview_text"] = json!(text);
                        message["provisional"] = json!(true);
                    }
                }
            }
        }
        RequestState::Cancelled => message["state"] = json!("cancelled"),
        RequestState::Finished(outcome) => {
            message["state"] = json!("finished");
            match outcome {
                RequestOutcome::Success(response) => {
                    message["outcome"] = json!("success");
                    message["text"] = json!(response.text);
                    message["event_id"] = json!(response.event_id);
                    if include_audio && let Some(audio) = &response.audio {
                        message["audio"] = json!({"format":"wave","bytes":audio.bytes.as_ref()});
                    }
                }
                RequestOutcome::VoiceGenerationFailed { response, error } => {
                    message["outcome"] = json!("voice_error");
                    message["text"] = json!(response.text);
                    message["event_id"] = json!(response.event_id);
                    message["error"] = json!(error.to_string());
                }
                RequestOutcome::TextGenerationFailed(error) => {
                    message["outcome"] = json!("text_error");
                    message["error"] = json!(error.to_string());
                }
                RequestOutcome::InternalError(error) => {
                    message["outcome"] = json!("internal_error");
                    message["error"] = json!(error.message);
                    message["partial_text"] = json!(error.partial_text);
                }
            }
        }
    }
    message
}
