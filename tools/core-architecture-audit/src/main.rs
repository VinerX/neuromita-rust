mod cycles;
mod game_link_boundary;
mod rune_graph;
use quote::ToTokens;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use syn::{
    Attribute, ImplItem, Item, UseTree,
    visit::{self, Visit},
};

fn excluded(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        if a.path().is_ident("test") {
            return true;
        }
        if !a.path().is_ident("cfg") {
            return false;
        }
        let s = a.meta.to_token_stream().to_string().replace(' ', "");
        s == "cfg(test)" || s.starts_with("cfg(all(test,")
    })
}

fn attrs(i: &Item) -> &[Attribute] {
    match i {
        Item::Const(x) => &x.attrs,
        Item::Enum(x) => &x.attrs,
        Item::ExternCrate(x) => &x.attrs,
        Item::Fn(x) => &x.attrs,
        Item::ForeignMod(x) => &x.attrs,
        Item::Impl(x) => &x.attrs,
        Item::Macro(x) => &x.attrs,
        Item::Mod(x) => &x.attrs,
        Item::Static(x) => &x.attrs,
        Item::Struct(x) => &x.attrs,
        Item::Trait(x) => &x.attrs,
        Item::TraitAlias(x) => &x.attrs,
        Item::Type(x) => &x.attrs,
        Item::Union(x) => &x.attrs,
        Item::Use(x) => &x.attrs,
        _ => &[],
    }
}

fn use_paths(
    tree: &UseTree,
    prefix: &mut Vec<String>,
    f: &mut impl FnMut(&[String], Option<&str>),
) {
    match tree {
        UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            use_paths(&p.tree, prefix, f);
            prefix.pop();
        }
        UseTree::Group(g) => {
            for t in &g.items {
                use_paths(t, prefix, f);
            }
        }
        UseTree::Name(n) => {
            prefix.push(n.ident.to_string());
            f(prefix, None);
            prefix.pop();
        }
        UseTree::Rename(n) => {
            prefix.push(n.ident.to_string());
            f(prefix, Some(&n.rename.to_string()));
            prefix.pop();
        }
        UseTree::Glob(_) => {
            prefix.push("*".to_owned());
            f(prefix, None);
            prefix.pop();
        }
    }
}

#[derive(Default)]
struct Audit {
    nodes: BTreeSet<String>,
    aliases: BTreeMap<String, String>,
    edges: BTreeMap<(String, String), BTreeSet<String>>,
    files: BTreeSet<PathBuf>,
    errors: Vec<String>,
    desktop_boundary: bool,
    game_link_boundary: Option<game_link_boundary::Boundary>,
    rune_feature_boundary: bool,
    rune_dependency_graph: bool,
    rune_graph: rune_graph::RuneGraph,
}

struct Scanner<'a> {
    audit: &'a mut Audit,
    scope: Vec<String>,
    file: PathBuf,
    module_dir: PathBuf,
    in_state_impl: bool,
}

impl Scanner<'_> {
    // This is a source-path gate, not a compiler name resolver. Explicit rooted paths
    // and imports in feature implementations are checked, including aliased imports.
    fn feature_dependency(&mut self, segments: &[String], line: usize) {
        if self.audit.rune_feature_boundary
            && self.scope.first().map(String::as_str) == Some("components")
            && self.scope.get(1).is_some_and(|name| matches!(name.as_str(), "scoped_slot" | "scoped_combobox" | "control_visuals")) {
            let owner = self.scope[1].as_str();
            let local = |path: &[&str]| match path {
                ["components", name, ..] => *name == owner || (owner == "scoped_combobox" && *name == "scoped_slot"),
                ["theme", ..] => owner == "control_visuals",
                _ => false,
            };
            let names = segments.iter().map(String::as_str).collect::<Vec<_>>();
            let allowed = match names.as_slice() {
                ["crate", "desktop", rest @ ..] => local(rest),
                ["crate", ..] | ["neuromita", ..] => false,
                ["super", ..] => {
                    let mut path = self.scope.iter().map(String::as_str).collect::<Vec<_>>();
                    let mut suffix = names.as_slice();
                    while let ["super", rest @ ..] = suffix { path.pop(); suffix = rest; }
                    path.extend_from_slice(suffix);
                    local(&path)
                }
                ["rune", name, ..] => owner != "scoped_slot"
                    && !matches!(*name, "StateAccess" | "StateRef" | "Runtime" | "AppHandle" | "AppSpec" | "App" | "*"),
                ["rune_kit" | "rune_core", ..] => owner != "scoped_slot",
                _ => true,
            };
            if !allowed {
                self.audit.errors.push(format!(
                    "Rune shared control dependency bypass at {}:{line}: {}",
                    self.file.display(), segments.join("::")
                ));
            }
            return;
        }
        if self.audit.rune_feature_boundary && self.scope.first().map(String::as_str) == Some("model_catalog") {
            let names = segments.iter().map(String::as_str).collect::<Vec<_>>();
            let allowed = match names.as_slice() {
                ["crate", "desktop", "model_catalog", ..] => true,
                ["crate", ..] | ["rune" | "rune_kit" | "rune_core", ..] => false,
                ["super", ..] => {
                    let mut path = self.scope.iter().map(String::as_str).collect::<Vec<_>>();
                    let mut suffix = names.as_slice();
                    while let ["super", rest @ ..] = suffix {
                        path.pop();
                        suffix = rest;
                    }
                    path.extend_from_slice(suffix);
                    path.first().copied() == Some("model_catalog")
                }
                _ => true,
            };
            if !allowed {
                self.audit.errors.push(format!(
                    "Rune model catalog dependency bypass at {}:{line}: {}",
                    self.file.display(), segments.join("::")
                ));
            }
            return;
        }
        if !self.audit.rune_feature_boundary || self.scope.first().map(String::as_str) != Some("features") || self.scope.len() < 2 {
            return;
        }
        let owner = &self.scope[1];
        let names = segments.iter().map(String::as_str).collect::<Vec<_>>();
        let local = |path: &[&str]| match path {
            ["features", "capture", "surface" | "CameraSettingsSurface", ..]
                if owner == "capture" && self.scope.get(2).is_some_and(|s| s == "owner") => false,
            ["features", "local_voice", "surface" | "VoiceSettingsSurface", ..]
                if owner == "local_voice" && self.scope.get(2).is_some_and(|s| s == "owner") => false,
            ["features", "session", "SessionSlot"] => matches!(owner.as_str(), "chat" | "history" | "inspector" | "memory"),
            ["features", feature, ..] => *feature == owner.as_str(),
            ["numeric_policy", ..] => owner == "speech",
            ["components", "scoped_combobox", "ScopedComboboxState"] => owner == "speech" || (matches!(owner.as_str(), "capture" | "local_voice") && self.scope.get(2).is_some_and(|s| s == "surface")),
            ["components", "scoped_slot", "ScopedSlot" | "SlotEpoch"] => owner == "capture" && self.scope.get(2).is_some_and(|s| s == "surface"),
            ["components", "control_visuals", "glyph" | "icon_button"] => owner == "speech",
            ["theme", "c" | "label" | "PANEL" | "TEXT" | "MUTED" | "ACCENT"] => owner == "speech",
            ["model_catalog", ..] => owner == "model_browser",
            _ => false,
        };
        let allowed = match names.as_slice() {
            ["crate", "desktop", rest @ ..] => local(rest),
            ["crate", "desktop_common", "contracts", "ChatOrigin"] => owner == "speech" || owner == "capture" || owner == "chat",
            ["crate", "desktop_common", "contracts", "capture", "View"] => owner == "capture",
            ["crate", "desktop_common", "contracts", "dataset", "ActiveDataset" | "DatasetView" | "Query"] => owner == "dataset",
            ["crate", "desktop_common", "contracts", "MemoryMaintenancePlan"] => owner == "memory",
            ["crate", "desktop_common", "contracts", "game", "Scope" | "Completion" | "WatchOwner"] => owner == "games",
            ["crate", ..] => false,
            ["super", ..] => {
                let mut path = self.scope.iter().map(String::as_str).collect::<Vec<_>>();
                let mut suffix = names.as_slice();
                while let ["super", rest @ ..] = suffix {
                    path.pop();
                    suffix = rest;
                }
                path.extend_from_slice(suffix);
                local(&path)
            }
            ["neuromita" | "rune" | "rune_kit" | "rune_core", ..] if owner == "session" => false,
            ["rune" | "rune_kit" | "rune_core", ..] if (owner == "presets" && self.scope.get(2).is_some_and(|s| s == "operations")) || (owner == "speech" && self.scope.get(2).is_some_and(|s| s == "microphone")) || (owner == "cloud_voice" && self.scope.get(2).is_some_and(|s| s == "portraits")) => false,
            ["rune" | "rune_kit" | "rune_core", ..] if owner == "telegram" || owner == "cloud_voice" || owner == "presets" =>
                matches!(names.as_slice(), ["rune", "TextEdit" | "SecretInput"] | ["rune", "TextEdit", "new"] | ["rune", "SecretInput", "empty" | "new"]),
            ["rune" | "rune_kit" | "rune_core", ..] if owner == "memory" || owner == "history" || owner == "inspector" || owner == "dataset" =>
                matches!(names.as_slice(), ["rune", "TextEdit"] | ["rune", "TextEdit", "new"]),
            ["rune" | "rune_kit" | "rune_core", ..] if owner == "chat" =>
                self.scope.get(2).is_some_and(|s| s == "composer") && matches!(names.as_slice(), ["rune", "TextEdit"] | ["rune", "TextEdit", "new"]),
            ["rune" | "rune_kit" | "rune_core", ..] if owner == "guide" || owner == "engine" || owner == "model_operations" || owner == "capture" || owner == "character_profile" || owner == "local_voice" || owner == "native_update" || owner == "beat_cache" || owner == "games" || owner == "gallery" || owner == "logs" || owner == "releases" || matches!(owner.as_str(), "mcp" | "web" | "knowledge" | "reminders" | "standard_controls") => false,
            ["rune", name, ..] => !matches!(*name, "StateAccess" | "StateRef" | "Runtime" | "AppHandle" | "AppSpec" | "App" | "*"),
            _ => true,
        };
        if !allowed {
            self.audit.errors.push(format!(
                "Rune feature dependency bypass at {}:{line}: {}",
                self.file.display(), segments.join("::")
            ));
        }
    }

    fn edge(&mut self, segments: &[String], line: usize) {
        if let Some(boundary) = &mut self.audit.game_link_boundary {
            boundary.reference(&self.scope, segments, format!("{}:{line}", self.file.display()));
        }
        self.feature_dependency(segments, line);
        if self.audit.rune_dependency_graph {
            self.audit.rune_graph.path(&self.scope, segments, format!("{}:{line}{}", self.file.display(), if self.in_state_impl { "[State-impl]" } else { "" }));
        }
        if self.audit.desktop_boundary
            && segments.first().is_some_and(|s| s == "neuromita")
            && (segments.get(1).is_some_and(|s| s == "api")
                || (segments.get(1).is_some_and(|s| s == "settings")
                    && segments.get(2).is_some_and(|s| s == "SettingsApi" || s == "*"))
                || (segments.get(1).is_some_and(|s| s == "finetune")
                    && segments.get(2).is_some_and(|s| matches!(s.as_str(), "FineTuneStore" | "FineTuneCollector" | "*")))
                || (segments.get(1).is_some_and(|s| s == "updater")
                    && match segments.get(2).map(String::as_str) {
                        Some("check") => segments.get(3).is_none_or(|s| matches!(s.as_str(), "check_native_update" | "download_native_update" | "*")),
                        Some("install") => segments.get(3).is_none_or(|s| matches!(s.as_str(), "prepare_reviewed_native_update" | "prepare_latest_native_update" | "schedule_prepared_native_update" | "cancel_scheduled_native_update" | "*")),
                        Some("*") => true,
                        _ => false,
                    }))
        {
            self.audit.errors.push(format!(
                "desktop authority bypass at {}:{line}: {}",
                self.file.display(), segments.join("::")
            ));
        }
        let Some(from) = self.scope.first() else {
            return;
        };
        let mut path = match segments.first().map(String::as_str) {
            Some("crate" | "neuromita") => Vec::new(),
            Some("self" | "super") => self.scope.clone(),
            _ => return,
        };
        let mut i = 0;
        while i < segments.len() {
            match segments[i].as_str() {
                "crate" | "neuromita" | "self" if i == 0 => {}
                "super" => {
                    path.pop();
                }
                _ => {
                    path.extend_from_slice(&segments[i..]);
                    break;
                }
            }
            i += 1;
        }
        let Some(to) = path.first() else {
            return;
        };
        let to = self.audit.aliases.get(to).unwrap_or(to);
        if from != to && self.audit.nodes.contains(to) {
            self.audit
                .edges
                .entry((from.clone(), to.clone()))
                .or_default()
                .insert(format!("{}:{line}", self.file.display()));
        } else if to == "*" {
            self.audit.errors.push(format!(
                "root glob import at {}:{line} cannot be attributed",
                self.file.display()
            ));
        }
    }

    fn module(&mut self, m: &syn::ItemMod) {
        let name = m.ident.to_string();
        let mut scope = self.scope.clone();
        scope.push(name.clone());
        if let Some(boundary) = &mut self.audit.game_link_boundary {
            boundary.module(&scope);
        }
        if self.audit.rune_dependency_graph { self.audit.rune_graph.module(&scope); }
        let module_dir = self.module_dir.join(&name);
        if let Some((_, items)) = &m.content {
            let mut s = Scanner {
                audit: self.audit,
                scope,
                file: self.file.clone(),
                module_dir,
                in_state_impl: false,
            };
            for i in items {
                s.visit_item(i);
            }
        } else {
            let explicit = m.attrs.iter().find_map(|a| {
                if !a.path().is_ident("path") {
                    return None;
                }
                let syn::Meta::NameValue(n) = &a.meta else {
                    return None;
                };
                let syn::Expr::Lit(l) = &n.value else {
                    return None;
                };
                let syn::Lit::Str(v) = &l.lit else {
                    return None;
                };
                Some(v.value())
            });
            let direct = self.module_dir.join(format!("{name}.rs"));
            let path = if let Some(p) = explicit {
                self.file.parent().unwrap().join(p)
            } else if direct.is_file() {
                direct
            } else {
                module_dir.join("mod.rs")
            };
            scan_file(self.audit, scope, path, module_dir);
        }
    }
}

impl<'ast> Visit<'ast> for Scanner<'_> {
    fn visit_visibility(&mut self, _: &'ast syn::Visibility) {}

    fn visit_item(&mut self, i: &'ast Item) {
        if excluded(attrs(i)) {
            return;
        }
        if self.audit.game_link_boundary.is_some() {
            if self.scope.is_empty() && !matches!(i, Item::Mod(m) if m.ident == "game_link")
                && !matches!(i, Item::Use(_))
            {
                return;
            }
            if attrs(i).iter().any(|a| a.path().segments.last().is_some_and(|s| s.ident == "test")) {
                return;
            }
        }
        if let Item::Mod(m) = i {
            self.module(m);
        } else {
            visit::visit_item(self, i);
        }
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        let old = self.in_state_impl;
        self.in_state_impl = matches!(item.self_ty.as_ref(), syn::Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "State"));
        visit::visit_item_impl(self, item);
        self.in_state_impl = old;
    }
    fn visit_impl_item(&mut self, i: &'ast ImplItem) {
        let a = match i {
            ImplItem::Const(x) => &x.attrs[..],
            ImplItem::Fn(x) => &x.attrs[..],
            ImplItem::Type(x) => &x.attrs[..],
            ImplItem::Macro(x) => &x.attrs[..],
            _ => &[],
        };
        if !excluded(a) {
            visit::visit_impl_item(self, i);
        }
    }
    fn visit_item_use(&mut self, i: &'ast syn::ItemUse) {
        use_paths(&i.tree, &mut Vec::new(), &mut |p, alias| {
            if let Some(boundary) = &mut self.audit.game_link_boundary {
                boundary.import(&self.scope, p, alias);
            }
            self.edge(p, i.use_token.span.start().line)
        });
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Some(boundary) = &mut self.audit.game_link_boundary
            && self.scope.first().is_some_and(|s| s == "game_link")
        {
            let tokens = syn::buffer::TokenBuffer::new2(mac.tokens.clone());
            game_link_boundary::macro_paths(tokens.begin(), &mut |path, line| {
                boundary.reference(&self.scope, path, format!("{}:{line}", self.file.display()));
            });
        }
        visit::visit_macro(self, mac);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if self.audit.rune_feature_boundary
            && self.scope.first().is_some_and(|name| name == "pages")
            && self.scope.get(1).is_some_and(|name| name == "sandbox")
            && matches!(call.method.to_string().as_str(), "composer" | "operations")
            && matches!(call.receiver.as_ref(), syn::Expr::MethodCall(owner) if owner.method == "chat")
        {
            self.audit.errors.push(format!("Rune view owner method bypass at {}:{}: chat().{}()",
                self.file.display(), call.method.span().start().line, call.method));
        }
        visit::visit_expr_method_call(self, call);
    }
    fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
        let root = self.scope.first().map(String::as_str);
        let page = self.scope.get(1).map(String::as_str);
        if self.audit.rune_feature_boundary && !self.in_state_impl
            && matches!(root, Some("character_data" | "character_history_actions" | "character_memory" | "character_memory_graph" | "character_inspector"))
            && let syn::Member::Named(name) = &field.member && name == "characters_ui"
        {
            self.audit.errors.push(format!("Rune character data renderer bypass at {}:{}: {}", self.file.display(), name.span().start().line, name));
        }
        if self.audit.rune_feature_boundary && (matches!(root, Some("pages" | "api_routing" | "api_resilience" | "api_parameters")) || (root == Some("api_models") && page == Some("view")) || (root == Some("components") && page == Some("speech_surface"))) {
            if let syn::Member::Named(name) = &field.member {
                let name_str = name.to_string();
                if matches!(name_str.as_str(), "gallery_ui" | "log_ui" | "release_ui" | "wiki_ui"
                    | "mcp_ui" | "web_ui" | "knowledge_ui" | "reminders_ui" | "numeric_ui"
                    | "beat_cache_folder_work" | "beat_ui" | "update_ui" | "settings_ui" | "pending_language")
                    || (root == Some("pages") && page == Some("characters") && matches!(name_str.as_str(), "characters_ui" | "api_ui"))
                    || ((root == Some("pages") && matches!(page, Some("api" | "api_pipeline")) || matches!(root, Some("api_routing" | "api_resilience" | "api_parameters")) || root == Some("api_models") && page == Some("view")) && name_str == "api_ui")
                    || (page == Some("engine") && matches!(name_str.as_str(), "engine_ui" | "hub"))
                    || (page == Some("hub") && self.scope.get(2).is_some_and(|s| s == "detail") && name_str == "engine_ui")
                    || (root == Some("components") && page == Some("speech_surface") && matches!(name_str.as_str(), "speech" | "chat" | "settings" | "engine_ui"))
                    || (page == Some("voice_forms") && name_str == "cloud_voice_ui")
                    || (page == Some("logs") && name_str == "sandbox_ui")
                    || (page == Some("sandbox") && self.scope.get(2).is_none_or(|s| matches!(s.as_str(), "inspector" | "request_progress" | "messages" | "message_media"))
                        && matches!(name_str.as_str(), "sandbox_ui" | "engine_ui" | "games_ui"))
                    || (page == Some("settings") && matches!(name_str.as_str(), "tab_scroll" | "translations")) {
                    self.audit.errors.push(format!("Rune view owner field bypass at {}:{}: {}",
                        self.file.display(), name.span().start().line, name));
                }
            }
        }
        visit::visit_expr_field(self, field);
    }
    fn visit_path(&mut self, p: &'ast syn::Path) {
        let names = p
            .segments
            .iter()
            .map(|x| x.ident.to_string())
            .collect::<Vec<_>>();
        if let Some(first) = p.segments.first() {
            self.edge(&names, first.ident.span().start().line);
        }
        visit::visit_path(self, p);
    }
}

fn scan_file(audit: &mut Audit, scope: Vec<String>, file: PathBuf, module_dir: PathBuf) {
    let ast = fs::read_to_string(&file)
        .map_err(|e| e.to_string())
        .and_then(|s| syn::parse_file(&s).map_err(|e| e.to_string()));
    match ast {
        Ok(ast) => {
            audit.files.insert(file.clone());
            let mut s = Scanner {
                audit,
                scope,
                file,
                module_dir,
                in_state_impl: false,
            };
            for i in &ast.items {
                s.visit_item(i);
            }
        }
        Err(e) => audit.errors.push(format!("{}: {e}", file.display())),
    }
}

fn main() {
    let root = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "src/lib.rs".to_owned()),
    );
    let ast = syn::parse_file(&fs::read_to_string(&root).expect("read library root"))
        .expect("parse library root");
    let mut audit = Audit {
        desktop_boundary: std::env::args().skip(2).any(|arg| arg == "--desktop-boundary"),
        game_link_boundary: std::env::args()
            .skip(2)
            .any(|arg| arg == "--game-link-boundary")
            .then(game_link_boundary::Boundary::default),
        rune_feature_boundary: std::env::args().skip(2).any(|arg| matches!(arg.as_str(), "--rune-feature-boundary" | "--rune-dependency-graph")),
        rune_dependency_graph: std::env::args().skip(2).any(|arg| arg == "--rune-dependency-graph"),
        ..Audit::default()
    };
    for i in &ast.items {
        if excluded(attrs(i)) {
            continue;
        }
        if let Item::Mod(m) = i {
            audit.nodes.insert(m.ident.to_string());
        }
    }
    for i in &ast.items {
        if excluded(attrs(i)) {
            continue;
        }
        if let Item::Use(u) = i {
            use_paths(&u.tree, &mut Vec::new(), &mut |p, alias| {
                let p = if p.first().is_some_and(|x| x == "crate" || x == "self") {
                    &p[1..]
                } else {
                    p
                };
                if p.len() >= 2 && audit.nodes.contains(&p[0]) {
                    audit
                        .aliases
                        .insert(alias.unwrap_or(p.last().unwrap()).to_owned(), p[0].clone());
                }
            });
        }
    }
    scan_file(
        &mut audit,
        Vec::new(),
        root.clone(),
        root.parent().unwrap_or(Path::new(".")).to_owned(),
    );
    if audit.rune_dependency_graph {
        audit.errors.extend(audit.rune_graph.report(&audit.aliases));
    }
    if let Some(boundary) = &audit.game_link_boundary {
        audit.errors.extend(boundary.report());
    }
    if audit.desktop_boundary || audit.rune_feature_boundary || audit.game_link_boundary.is_some() {
        for error in &audit.errors {
            eprintln!("{error}");
        }
        eprintln!("boundary reachable_files={}", audit.files.len());
        if !audit.errors.is_empty() {
            std::process::exit(1);
        }
        return;
    }
    for n in &audit.nodes {
        println!("NODE\t{n}");
    }
    for ((a, b), sites) in &audit.edges {
        println!(
            "EDGE\t{a}\t{b}\t{}",
            sites.iter().cloned().collect::<Vec<_>>().join(",")
        );
    }
    for e in &audit.errors {
        eprintln!("{e}");
    }
    let mut remaining = audit.nodes.clone();
    let mut order = Vec::new();
    while !remaining.is_empty() {
        let next = remaining
            .iter()
            .find(|n| {
                !audit
                    .edges
                    .keys()
                    .any(|(a, b)| a == *n && remaining.contains(b))
            })
            .cloned();
        let Some(n) = next else {
            break;
        };
        remaining.remove(&n);
        order.push(n);
    }
    eprintln!(
        "modules={} edges={} reachable_files={}",
        audit.nodes.len(),
        audit.edges.len(),
        audit.files.len()
    );
    if !remaining.is_empty() {
        let (groups, dependents) = cycles::split(remaining.clone(), audit.edges.keys());
        for group in groups {
            eprintln!("dependency cycle group: {group:?}");
        }
        if !dependents.is_empty() {
            eprintln!("depend on a cycle: {dependents:?}");
        }
    }
    if !remaining.is_empty() || !audit.errors.is_empty() {
        std::process::exit(1);
    }
    println!("ORDER\t{}", order.join("\t"));
}
