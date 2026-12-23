use std::{
    future::{Future, pending},
    pin::Pin,
};

use neuromita::{
    presentation::{CapturePreview, ChatSelection, ConversationPresenter, SpeechChatPresenter},
    video_capture::{CameraDevice, VideoSource},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::contracts::ChatOrigin;
#[cfg(feature = "rune-ui")]
use super::contracts::capture::{Action, View};
#[cfg(not(feature = "rune-ui"))]
pub use super::contracts::capture::{Action, View};

enum ResultKind {
    Cameras(Result<Vec<CameraDevice>, String>),
    Capture(Result<CapturePreview, String>),
}

pub struct Completion {
    id: Uuid,
    result: ResultKind,
}

struct Job {
    id: Uuid,
    origin: ChatOrigin,
    cancellation: CancellationToken,
    kind: Option<neuromita::video_capture::CaptureKind>,
    future: Pin<Box<dyn Future<Output = ResultKind> + Send>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

struct Staged<T> {
    id: Uuid,
    origin: ChatOrigin,
    value: T,
}

async fn commit_staged<T, R>(
    staged: &mut Option<Staged<T>>,
    origin: ChatOrigin,
    id: Uuid,
    commit: impl AsyncFnOnce(&T) -> Result<R, String>,
) -> Result<R, String> {
    let preview = staged.as_ref().ok_or("Нет подготовленного снимка")?;
    if preview.origin != origin || preview.id != id {
        return Err("Снимок устарел. Проверьте текущий предварительный просмотр".into());
    }
    let result = commit(&preview.value).await?;
    *staged = None;
    Ok(result)
}

pub struct State {
    presenter: ConversationPresenter,
    cameras: Vec<CameraDevice>,
    camera_inventory: Uuid,
    preview: Option<Staged<CapturePreview>>,
    job: Option<Job>,
    status: String,
}

impl State {
    pub fn new(presenter: ConversationPresenter) -> Self {
        Self {
            presenter,
            cameras: Vec::new(),
            camera_inventory: Uuid::new_v4(),
            preview: None,
            job: None,
            status: String::new(),
        }
    }

    pub fn clear(&mut self) {
        self.job = None;
        self.preview = None;
        self.status.clear();
    }

    pub fn revoke_disabled(&mut self, settings: &neuromita::settings::CaptureSettings) -> bool {
        let cancel = self
            .job
            .as_ref()
            .and_then(|job| job.kind)
            .is_some_and(|kind| !kind.allowed(settings));
        let discard = self
            .preview
            .as_ref()
            .is_some_and(|preview| !preview.value.kind().allowed(settings));
        if cancel {
            self.job = None;
        }
        if discard {
            self.preview = None;
        }
        if cancel || discard {
            self.status.clear();
        }
        cancel || discard
    }

    pub fn view(&self) -> View {
        View {
            available: self.presenter.can_capture_video(),
            cameras: self
                .cameras
                .iter()
                .map(|camera| camera.name.clone())
                .collect(),
            camera_ids: self
                .cameras
                .iter()
                .map(|camera| camera.id().to_owned())
                .collect(),
            camera_inventory: self.camera_inventory,
            busy: self.job.is_some(),
            frames: self
                .preview
                .as_ref()
                .map(|p| p.value.frames())
                .unwrap_or_default(),
            preview_id: self.preview.as_ref().map(|p| p.id),
            preview_origin: self.preview.as_ref().map(|p| p.origin),
            status: self.status.clone(),
        }
    }

    pub async fn action(
        &mut self,
        origin: ChatOrigin,
        action: Action,
        speech: &SpeechChatPresenter,
    ) -> Option<String> {
        match action {
            Action::Discard => self.clear(),
            Action::Commit(id, text) => return self.commit(origin, id, text, speech).await,
            action => {
                if self.job.is_some() || self.preview.is_some() {
                    self.status = "Завершите или отмените текущий захват".into();
                    return None;
                }
                self.status.clear();
                match action {
                    Action::ListCameras => {
                        self.cameras.clear();
                        self.camera_inventory = Uuid::new_v4();
                        let presenter = self.presenter.clone();
                        self.start(origin, None, move |stop| async move {
                            ResultKind::Cameras(
                                presenter
                                    .list_cameras(&stop)
                                    .await
                                    .map_err(|e| e.to_string()),
                            )
                        });
                    }
                    Action::Screen(count) => self.grab(origin, VideoSource::Screen, count),
                    Action::SelectedCamera => {
                        let presenter = self.presenter.clone();
                        self.start(
                            origin,
                            Some(neuromita::video_capture::CaptureKind::Webcam),
                            move |stop| async move {
                                ResultKind::Capture(
                                    presenter
                                        .prepare_selected_camera(origin.character, &stop)
                                        .await,
                                )
                            },
                        );
                    }
                    _ => unreachable!(),
                }
            }
        }
        None
    }

    async fn commit(
        &mut self,
        origin: ChatOrigin,
        id: Uuid,
        text: String,
        speech: &SpeechChatPresenter,
    ) -> Option<String> {
        match commit_staged(&mut self.preview, origin, id, async |preview| {
            speech
                .commit_capture(
                    ChatSelection {
                        character: origin.character,
                        revision: origin.selection_revision,
                    },
                    preview,
                    text.clone(),
                )
                .await
        })
        .await
        {
            Ok(_) => {
                self.status.clear();
                Some(text)
            }
            Err(error) => {
                self.status = error;
                None
            }
        }
    }

    fn start<F: Future<Output = ResultKind> + Send + 'static>(
        &mut self,
        origin: ChatOrigin,
        kind: Option<neuromita::video_capture::CaptureKind>,
        run: impl FnOnce(CancellationToken) -> F,
    ) {
        let cancellation = CancellationToken::new();
        self.job = Some(Job {
            id: Uuid::new_v4(),
            origin,
            kind,
            future: Box::pin(run(cancellation.clone())),
            cancellation,
        });
    }

    fn grab(&mut self, origin: ChatOrigin, source: VideoSource, count: u8) {
        let presenter = self.presenter.clone();
        self.start(origin, Some(source.kind()), move |stop| async move {
            ResultKind::Capture(
                presenter
                    .prepare_capture(origin.character, source, count, &stop)
                    .await,
            )
        });
    }

    pub async fn next(&mut self) -> Completion {
        match self.job.as_mut() {
            Some(job) => Completion {
                id: job.id,
                result: job.future.as_mut().await,
            },
            None => pending().await,
        }
    }

    pub fn complete(&mut self, completion: Completion) {
        if !self.job.as_ref().is_some_and(|job| job.id == completion.id) {
            return;
        }
        let job = self.job.take().expect("matching capture job");
        match completion.result {
            ResultKind::Cameras(Ok(cameras)) => self.cameras = cameras,
            ResultKind::Capture(Ok(preview)) => {
                self.preview = Some(Staged {
                    id: job.id,
                    origin: job.origin,
                    value: preview,
                })
            }
            ResultKind::Cameras(Err(error)) | ResultKind::Capture(Err(error)) => {
                self.status = error
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::character::CharacterId;

    fn origin(revision: u64) -> ChatOrigin {
        ChatOrigin {
            character: CharacterId::Crazy,
            selection_revision: revision,
        }
    }

    #[tokio::test]
    async fn rejected_commit_retains_preview_and_only_success_consumes_it() {
        let id = Uuid::new_v4();
        let mut staged = Some(Staged {
            id,
            origin: origin(3),
            value: vec![1, 2, 3],
        });
        assert!(
            commit_staged(&mut staged, origin(3), id, async |_| Err::<(), _>(
                "write failed".into()
            ))
            .await
            .is_err()
        );
        assert_eq!(staged.as_ref().unwrap().value, [1, 2, 3]);
        assert!(
            commit_staged::<_, ()>(&mut staged, origin(5), id, async |_| panic!(
                "stale A-B-A commit"
            ))
            .await
            .is_err()
        );
        assert!(
            commit_staged::<_, ()>(&mut staged, origin(3), Uuid::new_v4(), async |_| panic!(
                "stale preview commit"
            ))
            .await
            .is_err()
        );
        assert_eq!(
            commit_staged(&mut staged, origin(3), id, async |v| Ok(v.len())).await,
            Ok(3)
        );
        assert!(staged.is_none());
        assert!(
            commit_staged::<_, ()>(&mut staged, origin(3), id, async |_| panic!(
                "duplicate commit"
            ))
            .await
            .is_err()
        );
    }

    #[test]
    fn dropping_capture_job_cancels_its_token() {
        let cancellation = CancellationToken::new();
        let job = Job {
            kind: None,
            id: Uuid::new_v4(),
            origin: origin(1),
            cancellation: cancellation.clone(),
            future: Box::pin(pending()),
        };
        assert!(!cancellation.is_cancelled());
        drop(job);
        assert!(cancellation.is_cancelled());
    }
}
