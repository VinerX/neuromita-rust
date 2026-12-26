//! Match Python's bilingual character names only inside the admitted memory projection.
//! History messages, user input, canonical facts and embedding requests stay unchanged.
use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};

static NAMES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"crazy\s+mita|безумн\w*(?:\s+мит\w*)?",
        r"kind\s+mita|добр(?:ая|ой|ую|ою)(?:\s+мит\w*)?",
        r"cappie|кепочк\w*",
        r"mila|мил(?:а|ы|е|у|ой|ою)",
        r"short-haired\s+mita|коротковолос\w*(?:\s+мит\w*)?",
        r"creepy\s+mita|жутк(?:ая|ой|ую|ою)(?:\s+мит\w*)?",
        r"sleepy\s+mita|сонн(?:ая|ой|ую|ою)(?:\s+мит\w*)?",
        r"ghostly\s+mita|призрачн(?:ая|ой|ую|ою)(?:\s+мит\w*)?",
        r"2d(?:\s+mita|\s+мит\w*)?|двумерн(?:ая|ой|ую|ою)\s+мит\w*",
        r"core|ядр(?:о|а|у|ом|е)",
        r"ring|кольц(?:о|а|у|ом|е)",
        r"misideplayer1|player\s*1|игрок(?:а|у|ом|е)?\s*(?:№\s*)?1|игрок(?:а|у|ом|е)?\s+с\s+интересным\s+именем",
    ]
    .into_iter()
    .map(|name| Regex::new(&format!(r"(?i)\b(?:{name})\b")).expect("valid memory name"))
    .collect()
});

/// A bare single digit disappears during lexical tokenization. Bind the number
/// to the name in the *ranking query* so Player 1 cannot match Player 10.
pub(super) fn player_query(query: &str) -> Cow<'_, str> {
    static HERO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:player\s*|игрок(?:а|у|ом|е)?\s*(?:№\s*)?)1\b").unwrap()
    });
    HERO.replace_all(query, "misideplayer1")
}

pub(super) struct MemoryNames<'q>(Vec<(&'static Regex, &'q str)>);

impl<'q> MemoryNames<'q> {
    pub fn from_query(query: &'q str) -> Self {
        Self(
            NAMES
                .iter()
                .filter_map(|re| re.find(query).map(|m| (re, m.as_str())))
                .collect(),
        )
    }

    /// Append the matched spelling to the ranking document only. Never expand a
    /// query into loose terms like "Mita" that would match unrelated characters.
    pub fn document<'a>(&self, content: &'a str, entities: &[String]) -> Cow<'a, str> {
        let mut indexed = Cow::Borrowed(content);
        for (pattern, spelling) in &self.0 {
            let found = pattern.find(content);
            if found.is_some_and(|m| m.as_str() == *spelling) {
                continue;
            }
            if found.is_some() || entities.iter().any(|name| pattern.is_match(name)) {
                let text = indexed.to_mut();
                text.push(' ');
                text.push_str(spelling);
            }
        }
        indexed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_number_is_not_a_generic_player_token() {
        for q in ["Player 1", "игрок №1", "игрока 1"] {
            let query = player_query(q);
            assert_eq!(query, "misideplayer1");
            let names = MemoryNames::from_query(&query);
            assert!(
                names
                    .document("phone", &["Player 1".into()])
                    .contains("misideplayer1")
            );
            assert_eq!(names.document("Игрок №10", &["Player".into()]), "Игрок №10");
        }
        assert_eq!(player_query("Игрок 10"), "Игрок 10");
    }

    #[test]
    fn russian_cases_and_english_names_are_bidirectional_and_bounded() {
        for (query, canonical) in [
            ("Безумной Митой", "Crazy Mita"),
            ("Доброй", "Kind Mita"),
            ("Кепочкой", "Cappie"),
            ("Милой", "Mila"),
            ("Коротковолосой Миты", "Short-Haired Mita"),
            ("Жуткую", "Creepy Mita"),
            ("Призрачной", "Ghostly Mita"),
            ("2D Митой", "2D Mita"),
            ("Ядром", "Core"),
            ("Кольцом", "Ring"),
            ("Игрок с интересным именем", "Player 1"),
            ("Сонной", "Sleepy Mita"),
        ] {
            for (name, other) in [(query, canonical), (canonical, query)] {
                let names = MemoryNames::from_query(name);
                assert!(names.document(other, &[]).ends_with(name));
                assert!(names.document("fact", &[other.to_owned()]).ends_with(name));
                assert_eq!(
                    names.document("Милан Milady Mita", &[]),
                    "Милан Milady Mita"
                );
            }
        }
        let names = MemoryNames::from_query("С Милой и Кепочкой");
        assert!(names.document("Mila", &[]).ends_with("Милой"));
        assert!(names.document("Cappie", &[]).ends_with("Кепочкой"));
    }
}
