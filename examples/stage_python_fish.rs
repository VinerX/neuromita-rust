//! Convert only into a new private staging directory. Never log voice data or keys.
use neuromita::{
    preset_transfer::python_providers::initial_fish_catalog, remote_voice::RemoteVoiceStore,
};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), &'static str> {
    let paths = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let [source, target] = paths.as_slice() else {
        return Err("expected Python settings folder and new staging directory");
    };
    if !target.is_absolute() {
        return Err("absolute staging directory required");
    }
    let catalog =
        initial_fish_catalog(source.clone()).map_err(|_| "incompatible Fish Audio catalog")?;
    fs::create_dir(target).map_err(|_| "cannot create new staging directory")?;
    let store = RemoteVoiceStore {
        path: target.join("remote_voice.rust.json"),
    };
    store
        .save(&catalog)
        .map_err(|_| "cannot save Fish Audio catalog")?;
    let saved = store
        .load()
        .map_err(|_| "cannot reopen Fish Audio catalog")?;
    if serde_json::to_value(&saved).map_err(|_| "invalid output")?
        != serde_json::to_value(&catalog).map_err(|_| "invalid input")?
    {
        return Err("Fish Audio round trip changed the catalog");
    }
    println!("{}", saved.presets.len());
    Ok(())
}
