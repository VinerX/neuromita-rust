use super::theme::c;
use rune::{El, Image, ImageCache, SurfaceFit, el};
use std::{collections::HashMap, sync::Arc};

pub struct Assets {
    pub background: Image,
    pub logo: Image,
    portraits: HashMap<neuromita::character::CharacterId, Image>,
    icons: HashMap<&'static str, Image>,
}

impl Assets {
    pub fn load() -> Self {
        let assets = Self::queue(Arc::new(|| {}));
        for image in assets.icons.values().chain(assets.portraits.values()) {
            image.wait().expect("embedded desktop asset");
        }
        assets.background.wait().expect("embedded Home artwork");
        assets.logo.wait().expect("embedded NeuroMita logo");
        assets
    }

    pub fn queue(wake: rune_core::Waker) -> Self {
        let cache = ImageCache::new(wake);
        let background = cache.load(&include_bytes!("../../../assets/launcher_ui/bg.jpg")[..]);
        let logo = cache.load(&include_bytes!("../../../assets/launcher_ui/NM_Logo.png")[..]);
        let sources: &[(&str, &[u8])] = &[
            (
                "backend-nvidia",
                include_bytes!("../../../assets/icons/ai-hub/nvidia.svg"),
            ),
            (
                "provider-aiio",
                include_bytes!("../../../assets/providers/aiio.svg"),
            ),
            (
                "provider-chutes",
                include_bytes!("../../../assets/providers/chutes.svg"),
            ),
            (
                "provider-google",
                include_bytes!("../../../assets/providers/google.svg"),
            ),
            (
                "provider-groq",
                include_bytes!("../../../assets/providers/groq.svg"),
            ),
            (
                "provider-kodikrouter",
                include_bytes!("../../../assets/providers/kodikrouter.svg"),
            ),
            (
                "provider-lmstudio",
                include_bytes!("../../../assets/providers/lmstudio.svg"),
            ),
            (
                "provider-mistral-color",
                include_bytes!("../../../assets/providers/mistral-color.svg"),
            ),
            (
                "provider-ollama",
                include_bytes!("../../../assets/providers/ollama.svg"),
            ),
            (
                "provider-openai",
                include_bytes!("../../../assets/providers/openai.svg"),
            ),
            (
                "provider-openrouter",
                include_bytes!("../../../assets/providers/openrouter.svg"),
            ),
            (
                "provider-proxyapi",
                include_bytes!("../../../assets/providers/proxyapi.svg"),
            ),
            (
                "provider-together-color",
                include_bytes!("../../../assets/providers/together-color.svg"),
            ),
            (
                "home",
                include_bytes!("../../../assets/icons/fontawesome/house.svg"),
            ),
            (
                "settings",
                include_bytes!("../../../assets/icons/fontawesome/gear.svg"),
            ),
            (
                "sandbox",
                include_bytes!("../../../assets/icons/fontawesome/flask.svg"),
            ),
            (
                "hub",
                include_bytes!("../../../assets/icons/ai-hub/sparkles.svg"),
            ),
            (
                "tts",
                include_bytes!("../../../assets/icons/ai-hub/waveform.svg"),
            ),
            (
                "asr",
                include_bytes!("../../../assets/icons/ai-hub/microphone.svg"),
            ),
            (
                "runtime",
                include_bytes!("../../../assets/icons/ai-hub/microchip.svg"),
            ),
            (
                "rag",
                include_bytes!("../../../assets/icons/ai-hub/cube.svg"),
            ),
            (
                "extension",
                include_bytes!("../../../assets/icons/ai-hub/puzzle.svg"),
            ),
            (
                "refresh",
                include_bytes!("../../../assets/icons/fontawesome/rotate-right.svg"),
            ),
            (
                "releases",
                include_bytes!("../../../assets/icons/fontawesome/rectangle-list.svg"),
            ),
            (
                "gallery",
                include_bytes!("../../../assets/icons/fontawesome/images.svg"),
            ),
            (
                "wiki",
                include_bytes!("../../../assets/icons/fontawesome/book-open.svg"),
            ),
            (
                "logs",
                include_bytes!("../../../assets/icons/fontawesome/list.svg"),
            ),
            (
                "github",
                include_bytes!("../../../assets/icons/fontawesome/github.svg"),
            ),
            (
                "discord",
                include_bytes!("../../../assets/icons/fontawesome/discord.svg"),
            ),
            (
                "youtube",
                include_bytes!("../../../assets/icons/fontawesome/youtube.svg"),
            ),
            (
                "boosty",
                include_bytes!("../../../assets/icons/material/fire.svg"),
            ),
            (
                "globe",
                include_bytes!("../../../assets/icons/fontawesome/globe.svg"),
            ),
            (
                "rust",
                include_bytes!("../../../assets/icons/fontawesome/rust.svg"),
            ),
            (
                "unity",
                include_bytes!("../../../assets/icons/material/unity.svg"),
            ),
            (
                "play",
                include_bytes!("../../../assets/icons/fontawesome/play.svg"),
            ),
            (
                "down",
                include_bytes!("../../../assets/icons/fontawesome/chevron-down.svg"),
            ),
            (
                "external",
                include_bytes!("../../../assets/icons/fontawesome/external-link.svg"),
            ),
            (
                "check",
                include_bytes!("../../../assets/icons/fontawesome/check.svg"),
            ),
        ];
        let icons = sources
            .iter()
            .map(|(key, bytes)| (*key, cache.svg(*bytes, 64.0, 1.0)))
            .collect();
        use neuromita::character::CharacterId;
        let portraits = [
            (
                CharacterId::Crazy,
                &include_bytes!("../../../assets/avatars/crazy.png")[..],
            ),
            (
                CharacterId::Kind,
                &include_bytes!("../../../assets/avatars/kind.png")[..],
            ),
            (
                CharacterId::Cappie,
                &include_bytes!("../../../assets/avatars/cappie.png")[..],
            ),
            (
                CharacterId::ShortHair,
                &include_bytes!("../../../assets/avatars/shorthair.png")[..],
            ),
            (
                CharacterId::Mila,
                &include_bytes!("../../../assets/avatars/mila.png")[..],
            ),
            (
                CharacterId::Sleepy,
                &include_bytes!("../../../assets/avatars/sleepy.png")[..],
            ),
            (
                CharacterId::Ghost,
                &include_bytes!("../../../assets/avatars/ghost.png")[..],
            ),
            (
                CharacterId::Creepy,
                &include_bytes!("../../../assets/avatars/creepy.png")[..],
            ),
            (
                CharacterId::TwoD,
                &include_bytes!("../../../assets/avatars/twod.png")[..],
            ),
        ]
        .into_iter()
        .map(|(id, bytes)| (id, cache.load(bytes)))
        .collect();
        Self {
            background,
            logo,
            icons,
            portraits,
        }
    }
    pub fn icon(&self, key: &str, size: f32, color: &str) -> El {
        el().size(size, size)
            .pixels_fit(self.icons[key].pixels(), SurfaceFit::Fit)
            .pixels_tint(c(color))
    }
    pub fn provider(&self, key: &str, size: f32) -> El {
        let key = match key {
            "mistral" => "mistral-color",
            "together" => "together-color",
            other => other,
        };
        self.icons
            .get(format!("provider-{key}").as_str())
            .map(|image| {
                el().size(size, size)
                    .pixels_fit(image.pixels(), SurfaceFit::Fit)
            })
            .unwrap_or_else(|| {
                el().size(size, size)
                    .center()
                    .child(super::settings_kit::glyph(
                        '\u{f1e6}',
                        size * 0.65,
                        super::theme::MUTED,
                    ))
            })
    }
    pub fn portrait(&self, id: neuromita::character::CharacterId, size: f32) -> Option<El> {
        self.portraits.get(&id).map(|p| {
            el().size(size, size)
                .clip_rounded(size / 2.0)
                .pixels_fit(p.pixels(), SurfaceFit::Fill)
        })
    }
    pub fn logo(&self, size: f32) -> El {
        el().size(size, size)
            .pixels_fit(self.logo.pixels(), SurfaceFit::Fit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::character::CharacterId;

    #[test]
    fn embedded_character_portraits_cover_the_catalog() {
        let assets = Assets::load();
        for id in CharacterId::ALL {
            if id != CharacterId::GameMaster {
                assert!(
                    assets.portrait(id, 32.0).is_some(),
                    "missing portrait for {id}"
                );
            }
        }
    }
}
