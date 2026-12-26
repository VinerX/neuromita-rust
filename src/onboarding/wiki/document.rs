use std::collections::BTreeMap;

#[derive(Debug)]
pub struct WikiDocument {
    pub markdown: String,
    pub sections: Vec<WikiSection>,
}

#[derive(Debug)]
pub struct WikiSection {
    pub id: &'static str,
    pub anchor: String,
    pub offset: usize,
}

impl WikiDocument {
    pub fn section(&self, link: &str) -> Option<&WikiSection> {
        self.sections
            .iter()
            .find(|s| s.id == link)
            .or_else(|| self.sections.iter().find(|s| s.anchor == link))
    }

    pub(super) fn parse(source: &'static str) -> Self {
        let mut markdown = String::with_capacity(source.len());
        let mut sections = Vec::new();
        let mut duplicates = BTreeMap::<String, usize>::new();
        let mut fence = None;
        for line in source.split_inclusive('\n') {
            let offset = markdown.len();
            markdown.push_str(line);
            if let Some(ch) = line
                .trim_start()
                .chars()
                .next()
                .filter(|c| matches!(c, '\u{60}' | '~'))
                && line.trim_start().chars().take_while(|c| *c == ch).count() >= 3
            {
                if fence == Some(ch) {
                    fence = None;
                } else if fence.is_none() {
                    fence = Some(ch);
                }
                continue;
            }
            let count = line.bytes().take_while(|c| *c == b'#').count();
            if fence.is_some() || !(1..=6).contains(&count) {
                continue;
            }
            let Some(title) = line[count..].strip_prefix(' ') else {
                continue;
            };
            let (title, id) = title
                .trim_end()
                .strip_suffix(" -->")
                .and_then(|line| line.rsplit_once(" <!-- section:"))
                .expect("bundled Wiki heading requires a section ID");
            let mut slug = String::new();
            for ch in title.trim().chars().flat_map(char::to_lowercase) {
                if ch.is_alphanumeric() {
                    slug.push(ch);
                } else if (ch.is_whitespace() || ch == '-')
                    && !slug.is_empty()
                    && !slug.ends_with('-')
                {
                    slug.push('-');
                }
            }
            let base = slug.trim_end_matches('-').to_owned();
            if base.is_empty() {
                continue;
            }
            let occurrences = duplicates.entry(base.clone()).or_default();
            let anchor = if *occurrences == 0 {
                base
            } else {
                format!("{base}-{occurrences}")
            };
            *occurrences += 1;

            markdown.truncate(offset + count + 1 + title.len());
            markdown.push_str(if line.ends_with("\r\n") {
                "\r\n"
            } else if line.ends_with('\n') {
                "\n"
            } else {
                ""
            });
            sections.push(WikiSection { id, anchor, offset });
        }
        Self { markdown, sections }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headings_keep_offsets_across_hidden_metadata_and_code_blocks() {
        let doc = WikiDocument::parse(
            "# Быстрый старт! <!-- section:start -->\r\n~~~\n## example\n~~~\n## Test title <!-- section:one -->\n## Test title <!-- section:two -->",
        );
        assert_eq!(
            doc.markdown,
            "# Быстрый старт!\r\n~~~\n## example\n~~~\n## Test title\n## Test title"
        );
        assert_eq!(doc.sections.len(), 3);
        assert_eq!(doc.section("быстрый-старт").unwrap().id, "start");
        assert_eq!(doc.section("test-title-1").unwrap().id, "two");
        assert_eq!(
            doc.section("two").unwrap().offset,
            doc.markdown.rfind("##").unwrap()
        );
    }
}
