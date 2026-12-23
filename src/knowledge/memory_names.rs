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
    ]
    .into_iter()
    .map(|name| Regex::new(&format!(r"(?i)\b(?:{name})\b")).expect("valid memory name"))
    .collect()
});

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
    fn russian_cases_and_english_names_are_bidirectional_and_bounded() {
        for (query, canonical) in [
            ("Безумной Митой", "Crazy Mita"),
            ("Доброй", "Kind Mita"),
            ("Кепочкой", "Cappie"),
            ("Милой", "Mila"),
            ("Коротковолосой Миты", "Short-Haired Mita"),
            ("Жуткую", "Creepy Mita"),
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
