use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Boundary {
    imports: BTreeMap<Vec<String>, Vec<String>>,
    references: Vec<(Vec<String>, String)>,
    found: bool,
}

fn absolute(scope: &[String], segments: &[String]) -> Vec<String> {
    let mut path = scope.to_vec();
    let mut tail = segments;
    if let Some((head, rest)) = tail.split_first() {
        match head.as_str() {
            "crate" | "neuromita" => {
                path.clear();
                tail = rest;
            }
            "self" => tail = rest,
            _ => {}
        }
    }
    while tail.first().is_some_and(|s| s == "super") {
        path.pop();
        tail = &tail[1..];
    }
    path.extend_from_slice(tail);
    path
}

fn forbidden(path: &[String]) -> bool {
    match path.first().map(String::as_str) {
        Some("api" | "runtime" | "*") => true,
        Some("settings") => path.get(1).is_some_and(|s| s == "SettingsApi" || s == "*"),
        _ => false,
    }
}

impl Boundary {
    pub(super) fn module(&mut self, scope: &[String]) {
        if scope.len() == 1 && scope[0] == "game_link" {
            self.found = true;
        }
    }

    pub(super) fn import(&mut self, scope: &[String], segments: &[String], alias: Option<&str>) {
        let segments = if segments.last().is_some_and(|s| s == "self") {
            &segments[..segments.len() - 1]
        } else {
            segments
        };
        let Some(name) = segments.last() else { return };
        let local = alias.unwrap_or(name);
        if matches!(local, "*" | "_") {
            return;
        }
        let mut key = scope.to_vec();
        key.push(local.to_owned());
        let target = absolute(scope, segments);
        if key != target {
            self.imports.insert(key, target);
        }
    }

    pub(super) fn reference(&mut self, scope: &[String], segments: &[String], site: String) {
        if scope.first().is_some_and(|name| name == "game_link") {
            self.references.push((absolute(scope, segments), site));
        }
    }

    // Expand imported prefixes after scanning so imports may follow their uses.
    fn resolve(&self, mut path: Vec<String>) -> Vec<String> {
        let mut seen = BTreeSet::new();
        loop {
            let prefix = (1..=path.len()).rev().find(|&n| self.imports.contains_key(&path[..n]));
            let Some(n) = prefix else { return path };
            if !seen.insert(path[..n].to_vec()) {
                return path;
            }
            let mut next = self.imports[&path[..n]].clone();
            next.extend_from_slice(&path[n..]);
            path = next;
        }
    }

    pub(super) fn report(&self) -> Vec<String> {
        if !self.found {
            return vec!["GameLink boundary: missing production module game_link".into()];
        }
        let mut errors = BTreeSet::new();
        for (path, site) in &self.references {
            let resolved = self.resolve(path.clone());
            if forbidden(&resolved) {
                errors.insert(format!(
                    "GameLink static Core API bypass at {site}: crate::{}",
                    resolved.join("::")
                ));
            }
        }
        errors.into_iter().collect()
    }
}

// syn leaves bodies such as tokio::select! opaque. Inspect explicit paths in
// their token groups without treating quoted text as Rust source.
pub(super) fn macro_paths(mut cursor: syn::buffer::Cursor<'_>, visit: &mut impl FnMut(&[String], usize)) {
    while !cursor.eof() {
        if let Some((inner, _, _, next)) = cursor.any_group() {
            macro_paths(inner, visit);
            cursor = next;
        } else if let Some((head, next)) = cursor.ident() {
            let mut path = vec![head.to_string()];
            cursor = next;
            while let Some((first, after_first)) = cursor.punct() {
                let Some((second, after_second)) = after_first.punct() else { break };
                if first.as_char() != ':' || second.as_char() != ':' {
                    break;
                }
                let Some((name, next)) = after_second.ident() else { break };
                path.push(name.to_string());
                cursor = next;
            }
            if path.len() > 1 {
                visit(&path, head.span().start().line);
            }
        } else if let Some((_, next)) = cursor.token_tree() {
            cursor = next;
        } else {
            break;
        }
    }
}
