//! Scoped Wiki view/actions; canonical link resolution stays in onboarding.
use super::{
    features::wiki::section_target,
    settings_state::Tab,
    shell_route::{Mount, MountLease},
    state::{Page, State},
};
use neuromita::{
    onboarding::wiki::{self, WikiLink, WikiSettingsSection},
    settings::SettingsArea,
};
use rune::Tx;

#[derive(Clone, Copy)]
pub(super) struct WikiBinding {
    mount: MountLease,
    revision: u64,
    russian: bool,
}
pub(super) enum WikiIntent<'a> {
    Open(&'a str),
    Back,
    Forward,
    Language(bool),
}
pub(super) struct WikiRead<'a> {
    pub binding: WikiBinding,
    pub current: &'static wiki::WikiArticle,
    pub can_back: bool,
    pub can_forward: bool,
    pub russian: bool,
    pub error: Option<&'a str>,
}
impl State {
    pub(super) fn wiki_read(&self) -> Option<WikiRead<'_>> {
        let mount = self.mount_lease(Mount::Page(Page::Wiki))?;
        let russian = self
            .wiki_ui
            .russian(self.locale.as_str().eq_ignore_ascii_case("ru"));
        Some(WikiRead {
            binding: WikiBinding {
                mount,
                revision: self.wiki_ui.revision(),
                russian,
            },
            current: self.wiki_ui.current(),
            can_back: self.wiki_ui.can_back(),
            can_forward: self.wiki_ui.can_forward(),
            russian,
            error: self.wiki_ui.error(),
        })
    }
    pub(super) fn wiki_intent(
        &mut self,
        binding: WikiBinding,
        intent: WikiIntent<'_>,
        tx: &mut Tx,
    ) {
        if !self.admits_mount(binding.mount)
            || binding.revision != self.wiki_ui.revision()
            || binding.russian
                != self
                    .wiki_ui
                    .russian(self.locale.as_str().eq_ignore_ascii_case("ru"))
        {
            tx.live_only();
            return;
        }
        match intent {
            WikiIntent::Open(target) => open(self, target, tx),
            WikiIntent::Back => {
                if self.wiki_ui.back() {
                    restore_position(self, tx);
                } else {
                    tx.live_only();
                }
            }
            WikiIntent::Forward => {
                if self.wiki_ui.forward() {
                    restore_position(self, tx);
                } else {
                    tx.live_only();
                }
            }
            WikiIntent::Language(russian) => {
                if self.wiki_ui.set_language(russian) {
                    restore_position(self, tx);
                } else {
                    tx.live_only();
                }
            }
        }
    }
}

fn local(s: &State, ru: &str, en: &str) -> String {
    if s.locale.as_str() == "ru" {
        ru.into()
    } else {
        en.into()
    }
}

fn article_language(s: &State) -> &'static str {
    if s.wiki_ui
        .russian(s.locale.as_str().eq_ignore_ascii_case("ru"))
    {
        "ru"
    } else {
        "en"
    }
}

fn restore_position(s: &State, tx: &mut Tx) {
    let target = s
        .wiki_ui
        .anchor()
        .and_then(|anchor| section_target(s.wiki_ui.current(), article_language(s), anchor))
        .unwrap_or_else(|| "wiki-article-top".into());
    tx.scroll_into_view_in("wiki-scroll", target);
}

fn show_article(
    s: &mut State,
    tx: &mut Tx,
    article: &'static wiki::WikiArticle,
    anchor: Option<&str>,
) {
    let (section, target) = if let Some(anchor) = anchor {
        let language = article_language(s);
        let Some((section, target)) = article
            .document(language)
            .section(anchor)
            .map(|section| (section.id, format!("wiki-anchor-{}", section.anchor)))
        else {
            s.wiki_ui.set_error(Some(local(
                s,
                "Раздел в этой статье не найден.",
                "Section not found in this article.",
            )));
            return;
        };
        (Some(section), target)
    } else {
        (None, "wiki-article-top".into())
    };
    s.wiki_ui.select(article, section);
    tx.scroll_into_view_in("wiki-scroll", target);
}

fn settings(s: &mut State, tx: &mut Tx, section: WikiSettingsSection) {
    use WikiSettingsSection::*;
    let tab = Tab::Section(match section {
        Api => SettingsArea::Api,
        Characters => SettingsArea::Characters,
        Voice => SettingsArea::Voice,
        Language => SettingsArea::Language,
        Microphone => SettingsArea::Asr,
        Models | ModelsRag => SettingsArea::Models,
        Screen => SettingsArea::Images,
    });
    if !s.open_wiki_settings(tab, section == ModelsRag, tx) {
        let error = local(
            s,
            "Раздел скрыт. Включите его в общих настройках.",
            "This section is hidden. Enable it in General settings.",
        );
        s.wiki_ui.set_error(Some(error));
    }
}

fn open(s: &mut State, target: &str, tx: &mut Tx) {
    s.wiki_ui.set_error(None);
    match wiki::resolve_link(target) {
        Ok(WikiLink::Article { id, anchor }) => {
            show_article(s, tx, wiki::article(id).expect("resolved article"), anchor)
        }
        Ok(WikiLink::SamePageAnchor(anchor)) => {
            show_article(s, tx, s.wiki_ui.current(), Some(anchor))
        }
        Ok(WikiLink::AppHome) => s.navigate(Page::Home),
        Ok(WikiLink::AppSandbox) => s.navigate(Page::Sandbox),
        Ok(WikiLink::AppLogs) => s.navigate(Page::Logs),
        Ok(WikiLink::AppSettings) => s.navigate(Page::Settings),
        Ok(WikiLink::AppSettingsSection(section)) => settings(s, tx, section),
        Ok(WikiLink::External(address)) => {
            if let Err(error) = tx.open_url(address) {
                s.wiki_ui.set_error(Some(error.to_string()));
            }
        }
        Err(_) => {
            s.wiki_ui.set_error(Some(local(
                s,
                "Эта ссылка недоступна во встроенной Вики.",
                "This link is not available in the bundled Wiki.",
            )));
        }
    }
}
