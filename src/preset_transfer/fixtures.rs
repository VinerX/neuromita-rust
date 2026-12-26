use std::{fs, path::Path};

pub(super) struct Root(std::path::PathBuf);
impl Root {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir().join(format!("preset-tx-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn fixture_input(id: u32) -> (Vec<u8>, Vec<u8>) {
    let templates = serde_json::json!({"templates":{"3":{
        "name":"Google", "protocol_id":"google_gemini_default",
        "url":"", "default_model":"gemini-2.5-flash"
    }}});
    let presets = serde_json::json!({"presets":{id.to_string():{
        "id":id, "name":format!("Preset {id}"), "base":3,
        "protocol_id":"", "protocol_overrides":{}, "url":"",
        "default_model":"gemini-2.5-flash", "key":format!("private-{id}"),
        "model_settings":{"values":{
            "temperature":1.0,"max_tokens":3000,"thinking_level":"minimal"
        },"enabled":["max_tokens","thinking_level"]}
    }}});
    (
        serde_json::to_vec(&presets).unwrap(),
        serde_json::to_vec(&templates).unwrap(),
    )
}
