//! Bundled Wiki article history and stable heading identities.
use neuromita::onboarding::wiki;

#[derive(Debug, PartialEq, Eq)]
struct Visit {
    id: &'static str,
    anchor: Option<String>,
}

pub struct WikiUi {
    visits: Vec<Visit>,
    cursor: usize,
    russian: Option<bool>,
    error: Option<String>,
    revision: u64,
}

impl Default for WikiUi {
    fn default() -> Self {
        Self {
            visits: vec![Visit {
                id: "index.md",
                anchor: None,
            }],
            cursor: 0,
            russian: None,
            error: None,
            revision: 0,
        }
    }
}

impl WikiUi {
    pub fn current(&self) -> &'static wiki::WikiArticle {
        wiki::article(self.visits[self.cursor].id)
            .expect("only bundled wiki article IDs are recorded")
    }
    pub fn anchor(&self) -> Option<&str> {
        self.visits[self.cursor].anchor.as_deref()
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn can_back(&self) -> bool {
        self.cursor > 0
    }
    pub fn can_forward(&self) -> bool {
        self.cursor + 1 < self.visits.len()
    }
    pub fn russian(&self, interface_russian: bool) -> bool {
        self.russian.unwrap_or(interface_russian)
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }
    fn changed(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("Wiki revision exhausted");
        self.error = None;
    }
    pub fn select(&mut self, article: &'static wiki::WikiArticle, anchor: Option<&str>) {
        let visit = Visit {
            id: article.id,
            anchor: anchor.map(str::to_owned),
        };
        if self.visits[self.cursor] != visit {
            self.visits.truncate(self.cursor + 1);
            self.visits.push(visit);
            self.cursor += 1;
            self.changed();
        }
    }
    pub fn back(&mut self) -> bool {
        if !self.can_back() {
            return false;
        }
        self.cursor -= 1;
        self.changed();
        true
    }
    pub fn forward(&mut self) -> bool {
        if !self.can_forward() {
            return false;
        }
        self.cursor += 1;
        self.changed();
        true
    }
    pub fn set_language(&mut self, russian: bool) -> bool {
        if self.russian == Some(russian) {
            return false;
        }
        self.russian = Some(russian);
        self.changed();
        true
    }
}

// Explicit article-local identities; translated sections can be reordered
// and a section can exist in only one language.
pub fn section_target(article: &wiki::WikiArticle, language: &str, id: &str) -> Option<String> {
    article
        .document(language)
        .sections
        .iter()
        .find(|section| section.id == id)
        .map(|section| format!("wiki-anchor-{}", section.anchor))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn localized_headings_share_explicit_visit_identity() {
        let article = wiki::article("getting-started.md").unwrap();
        let ru_anchor = "первый-запуск";
        let id = article.document("ru").section(ru_anchor).unwrap().id;
        assert_eq!(id, "first-launch");
        let mut history = WikiUi::default();
        history.select(article, Some(id));
        history.set_language(false);
        assert!(history.back());
        assert!(history.forward());
        assert_eq!(
            section_target(history.current(), "en", history.anchor().unwrap()).as_deref(),
            Some("wiki-anchor-first-launch-checklist")
        );
        assert_eq!(
            section_target(article, "ru", id),
            Some(format!("wiki-anchor-{ru_anchor}"))
        );
        let home = wiki::article("home-news-updates-and-launch.md").unwrap();
        assert_eq!(section_target(home, "ru", "news-page"), None);
        assert!(section_target(home, "ru", "related").is_some());
    }

    #[test]
    fn history_preserves_same_page_anchors_and_replaces_forward_branch() {
        let mut ui = WikiUi::default();
        let article = wiki::article("getting-started.md").unwrap();
        ui.select(article, None);
        ui.select(article, Some("first"));
        ui.select(article, Some("second"));
        assert_eq!(ui.anchor(), Some("second"));
        assert!(ui.back());
        assert_eq!(ui.anchor(), Some("first"));
        assert!(ui.can_forward());
        assert!(ui.forward());
        assert_eq!(ui.anchor(), Some("second"));
        assert!(ui.back());
        ui.select(article, None);
        assert!(!ui.can_forward());
        assert!(ui.back());
        assert_eq!(ui.anchor(), Some("first"));
        assert!(ui.set_language(false));
        assert!(!ui.russian(true));
        assert_eq!(ui.anchor(), Some("first"));
        assert!(!ui.set_language(false));
    }
}
