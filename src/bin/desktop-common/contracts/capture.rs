use super::ChatOrigin;
use neuromita::video_capture::CapturedJpeg;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone)]
pub enum Action {
    ListCameras,
    Screen(u8),
    SelectedCamera,
    Discard,
    Commit(Uuid, String),
}

pub struct View {
    pub available: bool,
    pub cameras: Vec<String>,
    pub camera_ids: Vec<String>,
    pub camera_inventory: Uuid,
    pub busy: bool,
    pub frames: Arc<[CapturedJpeg]>,
    pub preview_id: Option<Uuid>,
    pub preview_origin: Option<ChatOrigin>,
    pub status: String,
}

impl View {
    pub fn camera_index(&self, id: &str) -> Option<usize> {
        self.camera_ids
            .iter()
            .position(|candidate| candidate == id)
            .filter(|&i| i < self.cameras.len())
    }
}
