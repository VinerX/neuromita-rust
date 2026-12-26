//! Best-effort read-only input discovery; this does not open a microphone.

use super::device::DeviceError;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, time::timeout};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioInputDevice {
    pub id: String,
    pub name: String,
    pub backend: String,
}

pub struct AudioInputCatalog;

impl AudioInputCatalog {
    pub fn media_binary(root: Option<&Path>, variable: &str, name: &str) -> Option<PathBuf> {
        let filename = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        };
        [
            std::env::var_os(variable).map(PathBuf::from),
            root.map(|root| root.join("AIData/bin").join(filename)),
        ]
        .into_iter()
        .flatten()
        .find(|path| path.is_absolute() && path.is_file())
    }

    pub async fn discover(ffmpeg: Option<&Path>) -> Result<Vec<AudioInputDevice>, DeviceError> {
        let mut devices = tokio::task::spawn_blocking(super::native::discover)
            .await
            .map_err(|error| DeviceError::Stopped(error.to_string()))??;
        if ffmpeg.is_some_and(|path| path.is_absolute() && path.is_file()) {
            #[cfg(target_os = "linux")]
            if let Some(output) = Self::run("pactl", &["list", "short", "sources"]).await {
                devices.extend(parse_pulse_sources(&output));
            }
            #[cfg(target_os = "windows")]
            if let Some(output) = Self::run(
                ffmpeg.unwrap().to_string_lossy().as_ref(),
                &[
                    "-hide_banner",
                    "-list_devices",
                    "true",
                    "-f",
                    "dshow",
                    "-i",
                    "dummy",
                ],
            )
            .await
            {
                devices.extend(parse_dshow_devices(&output));
            }
        }
        devices.sort_by(|a, b| (&a.backend, &a.name, &a.id).cmp(&(&b.backend, &b.name, &b.id)));
        devices.dedup_by(|a, b| a.backend == b.backend && a.id == b.id);
        Ok(devices)
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    async fn run(binary: &str, args: &[&str]) -> Option<String> {
        let child = Command::new(binary)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let output = timeout(Duration::from_secs(3), child.wait_with_output())
            .await
            .ok()?
            .ok()?;
        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        (text.len() <= 512 * 1024).then_some(text)
    }
}

#[cfg(target_os = "linux")]
fn parse_pulse_sources(text: &str) -> Vec<AudioInputDevice> {
    text.lines()
        .take(256)
        .filter_map(|line| {
            let fields = line.split('\t').collect::<Vec<_>>();
            let id = fields.get(1)?.trim();
            if id.is_empty() || id.contains(".monitor") || id.len() > 512 {
                return None;
            }
            Some(AudioInputDevice {
                id: id.into(),
                name: id.into(),
                backend: "pulse".into(),
            })
        })
        .collect()
}

#[cfg(any(target_os = "windows", test))]
fn parse_dshow_devices(text: &str) -> Vec<AudioInputDevice> {
    let mut audio = false;
    let mut devices: Vec<AudioInputDevice> = Vec::new();
    let mut last_audio = false;
    for line in text.lines().take(512) {
        if line.contains("DirectShow audio devices") {
            audio = true;
            last_audio = false;
            continue;
        }
        if line.contains("DirectShow video devices") {
            audio = false;
            last_audio = false;
            continue;
        }
        let Some((_, message)) = line.split_once(']') else {
            continue;
        };
        let message = message.trim();
        if let Some(alternative) = message.strip_prefix("Alternative name \"") {
            if last_audio
                && let Some((id, _)) = alternative.split_once('"')
                && !id.is_empty()
                && id.len() <= 506
                && let Some(device) = devices.last_mut()
            {
                device.id = format!("audio={id}");
            }
            last_audio = false;
            continue;
        }
        last_audio = false;
        let Some((name, suffix)) = message.strip_prefix('"').and_then(|s| s.split_once('"')) else {
            continue;
        };
        if !(suffix.trim() == "(audio)" || (audio && suffix.trim().is_empty()))
            || name.is_empty()
            || name.len() > 506
        {
            continue;
        }
        devices.push(AudioInputDevice {
            id: format!("audio={name}"),
            name: name.into(),
            backend: "dshow".into(),
        });
        last_audio = true;
    }
    devices
}

#[cfg(test)]
#[test]
fn dshow_parses_modern_and_legacy_audio_devices_and_stable_ids() {
    let devices = parse_dshow_devices(concat!(
        "[dshow @ x] \"Camera\" (video)\n",
        "[dshow @ x] Alternative name \"video-id\"\n",
        "[dshow @ x] \"Mic\" (audio)\n",
        "[dshow @ x] Alternative name \"mic-id\"\n",
        "[dshow @ x] DirectShow audio devices\n",
        "[dshow @ x] \"Other\"\n",
    ));
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].id, "audio=mic-id");
    assert_eq!(devices[1].id, "audio=Other");
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn pulse_excludes_loopback_monitors() {
        let result = parse_pulse_sources(
            "0\talsa_input.usb\tmodule-alsa-card.c\n1\talsa_output.monitor\tmodule-alsa-card.c",
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].id, "alsa_input.usb");
    }
}
