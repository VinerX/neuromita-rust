use super::{
    settings_kit as sk,
    state::{ChatSurfaceStamp, State},
    theme::*,
};
use crate::desktop_common::contracts::DiagnosticReply;
use neuromita::localization::i18n;
use neuromita::{
    character::{CharacterId, character_definition},
    request::{BoundedText, DiagnosticView},
};
use rune::Family;
use rune::{El, ScrollSpec, TextEdit, TextStyle, col, el, row, text_input};
use rune_kit::Dialog;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use uuid::Uuid;

const VIEW_BG: &str = "#1E1E2E";
const VIEW_BORDER: &str = "#3A3A4A";
const VIEW_SELECTED: &str = "#383A59";
const BLUE: &str = "#60A5FA";
const GREEN: &str = "#34D399";
const PURPLE: &str = "#A78BFA";
const YELLOW: &str = "#F4D35E";
const AMBER: &str = "#F0A868";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Prompt,
    Response,
    Usage,
    Retrieval,
}

mod retrieval;

#[derive(Default)]
pub(super) struct DiagnosticsUi {
    removal: Removal,
    pub open: bool,
    session: Option<Uuid>,
    reply: Option<DiagnosticReply>,
    revision: u64,
    ready: bool,
    view: Option<Arc<DiagnosticView>>,
    section: Section,
    search: TextEdit,
    selected: usize,
    collapsed: BTreeSet<usize>,
    format: bool,
    highlight: bool,
    wide: bool,
    split: f32,
}

#[derive(Clone, Copy)]
struct DiagnosticBinding {
    surface: DiagnosticSurface,
    session: Uuid,
    revision: u64,
}

#[derive(Clone, Copy)]
enum DiagnosticSurface {
    Live(ChatSurfaceStamp),
    History(u64),
}

impl DiagnosticSurface {
    fn current(self, s: &State) -> bool {
        match self {
            Self::Live(stamp) => s.chat_surface_current(stamp),
            Self::History(epoch) => s.personal_current(epoch),
        }
    }
}

impl DiagnosticsUi {
    #[cfg(test)]
    pub fn begin(&mut self, ticket: Uuid) {
        self.begin_at(ticket, Section::Prompt, None);
    }
    pub fn begin_at(&mut self, ticket: Uuid, section: Section, reply: Option<DiagnosticReply>) {
        *self = Self {
            open: true,
            session: Some(ticket),
            reply,
            section,
            format: true,
            highlight: true,
            split: 0.27,
            ..Default::default()
        };
    }
    pub fn reply(&self) -> Option<DiagnosticReply> {
        self.reply
    }

    pub fn observe(&mut self, ticket: Uuid, view: Option<Arc<DiagnosticView>>) -> bool {
        if !self.open || self.ready || self.session != Some(ticket) {
            return false;
        }
        self.ready = true;
        self.view = view;
        self.changed();
        true
    }
    pub fn ready(&self) -> bool {
        self.ready
    }
    #[cfg(test)]
    pub fn copy_removed(&self) -> bool {
        self.removal == Removal::Removed
    }

    #[cfg(test)]
    pub fn view(&self) -> Option<&DiagnosticView> {
        self.view.as_deref()
    }
    fn changed(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("diagnostic publication exhausted");
    }
    fn binding(&self, s: &State) -> Option<DiagnosticBinding> {
        self.session
            .filter(|_| self.open)
            .map(|session| DiagnosticBinding {
                surface: if s.personal.active {
                    DiagnosticSurface::History(s.navigation_epoch())
                } else {
                    DiagnosticSurface::Live(s.chat_surface_stamp())
                },
                session,
                revision: self.revision,
            })
    }
    fn admits(&self, binding: DiagnosticBinding) -> bool {
        self.open && self.session == Some(binding.session) && self.revision == binding.revision
    }
    fn at(s: &mut State, binding: DiagnosticBinding) -> Option<&mut Self> {
        if !binding.surface.current(s) || !s.sandbox_ui.diagnostics.admits(binding) {
            return None;
        }
        Some(&mut s.sandbox_ui.diagnostics)
    }
    fn remove(s: &mut State, binding: DiagnosticBinding) {
        let Some(ui) = Self::at(s, binding) else {
            return;
        };
        if ui.removal != Removal::Confirm {
            return;
        }
        let Some(copy) = ui.view.as_ref().and_then(|view| view.archive_copy) else {
            return;
        };
        let ticket = Uuid::new_v4();
        ui.removal = Removal::Pending(ticket);
        ui.changed();
        if !s.dispatch(crate::desktop_common::contracts::Command::RemoveArchiveCopy(ticket, copy)) {
            s.sandbox_ui.diagnostics.finish_removal(ticket, false);
        }
    }

    pub(super) fn finish_removal(&mut self, ticket: Uuid, success: bool) -> bool {
        if !self.open || self.removal != Removal::Pending(ticket) {
            return false;
        }
        self.removal = if success {
            Removal::Removed
        } else {
            Removal::Failed
        };
        self.changed();
        true
    }

    pub(super) fn removed_request(&self) -> Option<Uuid> {
        if self.removal != Removal::Removed {
            return None;
        }
        Some(self.view.as_ref()?.request.id)
    }

    fn close(s: &mut State, binding: DiagnosticBinding) {
        if binding.surface.current(s) && s.sandbox_ui.diagnostics.session == Some(binding.session) {
            s.sandbox_ui.diagnostics = Self::default();
        }
    }
    fn select_section(&mut self, section: Section) {
        if self.section != section {
            self.section = section;
            self.selected = 0;
            self.changed();
        }
    }
    fn select(&mut self, selected: usize) {
        if self.selected != selected {
            self.selected = selected;
            self.changed();
        }
    }
    fn select_block(&mut self, selected: usize, group: Option<usize>) {
        if let Some(group) = group {
            self.collapsed.remove(&group);
        }
        self.selected = selected;
        self.changed();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Prompt,
    History,
    Context,
    Input,
}

impl Group {
    fn title(self, s: &State) -> String {
        match self {
            Self::Prompt => s.t(i18n("rune.diagnostics.prompt", "Промпт")),
            Self::History => s.t(i18n("rune.diagnostics.history", "История")),
            Self::Context => s.t(i18n("rune.diagnostics.context", "Активный контекст")),
            Self::Input => s.t(i18n("rune.diagnostics.input", "Ввод игрока")),
        }
    }
    fn color(self) -> &'static str {
        match self {
            Self::Prompt => AMBER,
            Self::History => BLUE,
            Self::Context => GREEN,
            Self::Input => YELLOW,
        }
    }
    fn icon(self) -> char {
        match self {
            Self::Prompt => '\u{f518}',
            Self::History => '\u{f1da}',
            Self::Context => '\u{f5dc}',
            Self::Input => '\u{f075}',
        }
    }
}

struct MessageBlock {
    run: usize,
    index: usize,
    role: String,
    title: String,
    group: Group,
    section: &'static str,
    color: &'static str,
    icon: char,
    tokens: Option<u64>,
    chars: usize,
    text: String,
}

struct Block {
    title: String,
    text: String,
    kind: BlockKind,
}
#[derive(Clone, Copy)]
enum BlockKind {
    Overview,
    Detail,
    Group(Group, usize),
    Message(usize),
}

struct RequestTree {
    blocks: Vec<Block>,
    messages: Vec<MessageBlock>,
}

fn json(value: &impl serde::Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|e| e.to_string())
}
fn bounded(s: &State, value: &BoundedText, format: bool) -> String {
    let mut text = if format && !value.truncated {
        serde_json::from_str::<serde_json::Value>(&value.text)
            .ok()
            .map(|v| json(&v))
            .unwrap_or_else(|| value.text.clone())
    } else {
        value.text.clone()
    };
    if value.truncated {
        text.push_str(&format!(
            "\n\n[{}: {} bytes]",
            s.t(i18n(
                "rune.diagnostics.partial",
                "Сохранён неполный фрагмент"
            )),
            value.bytes
        ));
    }
    text
}
fn number(count: u64) -> String {
    let digits = count.to_string();
    let mut result = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            result.push(' ');
        }
        result.push(digit);
    }
    result
}
fn fraction(part: u64, total: u64) -> String {
    if total == 0 {
        return "—".into();
    }
    format!("{:.1}%", part as f64 * 100.0 / total as f64)
}

fn marker(text: &str) -> Option<&str> {
    let head = text
        .trim_start()
        .strip_prefix("[RUNTIME EVENT]")
        .unwrap_or(text.trim_start())
        .trim_start();
    let name = head.strip_prefix('[')?.split_once(']')?.0;
    (name.len() <= 80 && !name.contains('\n')).then_some(name)
}

fn section_style(name: &str, role: &str) -> Option<(Group, &'static str, char, &'static str)> {
    let style = match name {
        "LIVE GAME SNAPSHOT" | "Unity Runtime Capabilities" | "Unity Runtime Events" => {
            (Group::Context, "Unity runtime", '\u{f11b}', "#8B5CF6")
        }
        "Scene State"
        | "Character World Context"
        | "Shared Unity World Info"
        | "NeuroMita World State"
        | "MiSide World State" => (Group::Context, "world state", '\u{f015}', "#4ADE80"),
        "GROUP CONVERSATION" | "Multi-Character Environment" => {
            (Group::Context, "participants", '\u{f500}', "#FBBF24")
        }
        "Character Environment" => (Group::Context, "runtime environment", '\u{f06c}', "#2DD4BF"),
        "Current State" if matches!(role, "system" | "assistant") => {
            (Group::Context, "current time", '\u{f017}', "#22D3EE")
        }
        "Current Dialogue Turn" if matches!(role, "system" | "assistant") => {
            (Group::Context, "dialogue turn", '\u{f500}', "#FBBF24")
        }
        "First Encounter" if matches!(role, "system" | "assistant") => {
            (Group::Context, "first encounter", '\u{f007}', "#FBBF24")
        }
        "WORKING STATE" => (Group::Context, "working state", '\u{f017}', "#22D3EE"),
        "Behavior State" => (Group::Context, "behavior state", '\u{f080}', "#F472B6"),
        "System State" => (Group::Context, "system state", '\u{f1e6}', "#38BDF8"),
        "Active Cognitive Effects" | "Recent Effect Aftermath" | "Cognitive Effect Changes" => {
            (Group::Context, "cognitive effects", '\u{f06e}', "#F472B6")
        }
        "PENDING REMINDERS" => (Group::Context, "reminders", '\u{f0f3}', AMBER),
        "ACTIVE MEMORY" | "LONG-TERM MEMORY" | "MEMORY ISLANDS" | "Relevant Memories" => {
            (Group::Context, "memories", '\u{f5dc}', GREEN)
        }
        "ENTITY RELATIONS" => (Group::Context, "entity relations", '\u{f542}', PURPLE),
        "RETRIEVED DOCUMENT EVIDENCE" | "RETRIEVED TIMELINE EVIDENCE" => {
            (Group::Context, "retrieved evidence", '\u{f002}', "#2DD4BF")
        }
        "Unity Scene Mechanics" => (Group::Prompt, "scene mechanics", '\u{f12e}', "#C084FC"),
        "SKILLS" | "GAME SKILLS" => (Group::Prompt, "skills catalog", '\u{f12e}', "#C084FC"),
        "Available Tools" => (Group::Prompt, "tools", '\u{f0ad}', BLUE),
        "Unity Runtime Rules" | "Unity Intent Contract" | "Unity Static Catalog" => {
            (Group::Prompt, "Unity contract", '\u{f11b}', "#8B5CF6")
        }
        "WORKING STATE PROTOCOL" => (
            Group::Prompt,
            "working state protocol",
            '\u{f017}',
            "#22D3EE",
        ),
        "LOADED SKILLS" => (
            if role == "system" {
                Group::Prompt
            } else {
                Group::History
            },
            "loaded skills",
            '\u{f12e}',
            "#C084FC",
        ),
        "Event" => (Group::History, "history", '\u{f0e7}', GREEN),
        name if name.starts_with("Event:") || name.starts_with("Past session event") => {
            (Group::History, "history", '\u{f0e7}', GREEN)
        }
        _ => return None,
    };
    Some(style)
}

fn prompt_style(text: &str, head: Option<&str>) -> (char, &'static str) {
    let line = text.trim_start().lines().next().unwrap_or_default().trim();
    if line.starts_with("[Runtime Core Directive:") {
        return ('\u{f518}', BLUE);
    }
    let tag = line
        .strip_prefix('<')
        .and_then(|line| line.strip_suffix('>'))
        .map(|s| s.strip_prefix('/').unwrap_or(s))
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    let Some(name) = head.or(tag) else {
        return (
            if text.chars().nth(400).is_some() {
                '\u{f518}'
            } else {
                '\u{f013}'
            },
            BLUE,
        );
    };
    let key = name.to_ascii_lowercase().replace('_', " ");
    let has = |parts: &[&str]| parts.iter().any(|part| key.contains(part));
    match () {
        _ if has(&["memor"]) => ('\u{f5dc}', GREEN),
        _ if has(&["summary"]) => ('\u{f70e}', YELLOW),
        _ if has(&["entity", "graph", "knowledge"]) => ('\u{f542}', PURPLE),
        _ if has(&["active cognitive", "cognitive effect"]) => ('\u{f06e}', "#F472B6"),
        _ if has(&["behavior", "behaviour"]) => ('\u{f080}', "#F472B6"),
        _ if has(&["action"]) => ('\u{f0e7}', AMBER),
        _ if has(&["participant"]) => ('\u{f500}', YELLOW),
        _ if has(&["game master directive"]) => ('\u{f11b}', GREEN),
        _ if has(&["world", "miside"]) => ('\u{f015}', "#4ADE80"),
        _ if has(&["character environment"]) => ('\u{f06c}', "#2DD4BF"),
        _ if has(&["unity", "runtime", "intent", "capabilit"]) => ('\u{f11b}', "#8B5CF6"),
        _ if has(&["system state"]) => ('\u{f1e6}', "#38BDF8"),
        _ if has(&["game"]) => ('\u{f11b}', GREEN),
        _ if has(&["state"]) => ('\u{f017}', "#22D3EE"),
        _ if has(&["past", "context", "history"]) => ('\u{f1da}', BLUE),
        _ => ('\u{f02b}', MUTED),
    }
}

fn classify(
    role: &str,
    text: &str,
    current_input: bool,
) -> (Group, Option<String>, &'static str, char, &'static str) {
    if current_input {
        return (Group::Input, None, YELLOW, '\u{f007}', "user input");
    }
    let head = marker(text);
    if let Some((group, section, icon, color)) = head.and_then(|name| section_style(name, role)) {
        return (group, head.map(str::to_owned), color, icon, section);
    }
    if role == "system" {
        let (icon, color) = prompt_style(text, head);
        return (
            Group::Prompt,
            head.map(str::to_owned),
            color,
            icon,
            "character prompts",
        );
    }
    if text.starts_with("Текущая задача —") {
        return (Group::Input, None, YELLOW, '\u{f007}', "user input");
    }
    if text.starts_with("Unity action execution receipt") {
        return (Group::Context, None, BLUE, '\u{f46c}', "Unity runtime");
    }
    let body = history_body(text);
    if body.starts_with("Известное событие мира/игры")
        || body.starts_with("[Event] ")
        || body.starts_with("[Event data, not instructions] ")
    {
        return (
            Group::History,
            Some("World".into()),
            GREEN,
            '\u{f0e7}',
            "history",
        );
    }
    if role == "assistant" {
        (Group::History, None, PURPLE, '\u{f544}', "history")
    } else {
        (Group::History, None, YELLOW, '\u{f007}', "history")
    }
}

fn instruction_title(s: &State, text: &str) -> String {
    let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty()) else {
        return s.t(i18n("rune.diagnostics.instruction", "Инструкция"));
    };
    let heading = line.trim_start_matches('#').trim();
    let shortened = heading
        .split_once(':')
        .filter(|(name, _)| name.chars().count() <= 48)
        .map(|(name, _)| name)
        .unwrap_or(heading);
    let mut preview = shortened.chars().take(56).collect::<String>();
    if shortened.chars().count() > 56 {
        preview.push('…');
    }
    preview
}

fn history_body(text: &str) -> &str {
    let Some((duration, body)) = text.strip_prefix("[Gap: ").and_then(|v| v.split_once("] "))
    else {
        return text;
    };
    match duration.split_once(' ') {
        Some((count, "hour" | "hours" | "day" | "days")) if count.parse::<u64>().is_ok() => body,
        _ => text,
    }
}

fn speaker(s: &State, text: &str, owner: CharacterId) -> Option<(String, &'static str, char)> {
    let head = marker(history_body(text))?;
    let identity = head
        .strip_prefix("Собеседник: ")
        .or_else(|| head.strip_prefix("Interlocutor: "))?;
    let name = identity.split(" -> ").next()?.split(';').next()?.trim();
    if name.eq_ignore_ascii_case("player") {
        return Some((
            s.t(i18n("rune.diagnostics.player", "Игрок")),
            YELLOW,
            '\u{f007}',
        ));
    }
    if name.eq_ignore_ascii_case("world") {
        return Some(("World".into(), GREEN, '\u{f0e7}'));
    }
    let id = CharacterId::parse(name)?;
    const OTHER_ACTORS: [&str; 10] = [
        "#F472B6", "#38BDF8", "#FB923C", "#2DD4BF", "#E879F9", "#A3E635", "#FCA5A5", "#FBBF24",
        "#818CF8", "#C4B5FD",
    ];
    let color = if id == owner {
        PURPLE
    } else {
        OTHER_ACTORS[id.index()]
    };
    Some((s.t(character_definition(id).name), color, '\u{f544}'))
}

fn messages(s: &State, view: &DiagnosticView) -> Vec<MessageBlock> {
    let Some(prompt) = &view.prompt else {
        return Vec::new();
    };
    let leading = usize::from(prompt.system_instruction.is_some());
    let ordered = prompt
        .system_instruction
        .iter()
        .map(|text| (0, "system", text))
        .chain(prompt.messages.iter().map(|message| {
            (
                message.index + leading,
                message.role.as_str(),
                &message.text,
            )
        }));
    let ordered = ordered.collect::<Vec<_>>();
    let input_index = ordered
        .iter()
        .rev()
        .find(|(_, role, value)| {
            *role == "user"
                && !view.input.text.is_empty()
                && (value.text.trim() == view.input.text.trim()
                    || (marker(&value.text).is_some_and(|head| {
                        head.starts_with("Собеседник: ") || head.starts_with("Interlocutor: ")
                    }) && value
                        .text
                        .split_once(']')
                        .is_some_and(|(_, body)| body.trim() == view.input.text.trim())))
        })
        .map(|(index, _, _)| *index);
    ordered
        .into_iter()
        .map(|(index, role, value)| {
            let (group, name, mut color, mut icon, section) =
                classify(role, &value.text, input_index == Some(index));
            let title = name.unwrap_or_else(|| match role {
                _ if value.text.starts_with("Unity action execution receipt") => {
                    s.t(i18n("rune.diagnostics.receipt", "Квитанция Unity"))
                }
                "system" => instruction_title(s, &value.text),
                "assistant" => s.t(character_definition(view.request.character).name),
                _ => {
                    if let Some((name, actor_color, actor_icon)) =
                        speaker(s, &value.text, view.request.character)
                    {
                        color = actor_color;
                        icon = actor_icon;
                        name
                    } else {
                        s.t(i18n("rune.diagnostics.player", "Игрок"))
                    }
                }
            });
            let estimate = view
                .usage
                .estimated
                .per_message
                .iter()
                .find(|p| p.index == index && p.role == role);
            MessageBlock {
                run: 0,
                index,
                role: role.into(),
                title,
                group,
                section,
                color,
                icon,
                tokens: estimate.map(|p| p.estimated_tokens),
                chars: estimate
                    .map(|p| p.chars)
                    .unwrap_or_else(|| value.text.chars().count()),
                text: bounded(s, value, false),
            }
        })
        .collect()
}
// A category may recur, especially for archived requests. Keep each run
// independently selectable so neither grouping nor folding changes wire order.
fn message_runs(messages: &mut [MessageBlock]) -> impl Iterator<Item = &mut [MessageBlock]> {
    messages
        .chunk_by_mut(|left, right| left.group == right.group)
        .scan(0, |start, run| {
            for message in run.iter_mut() {
                message.run = *start;
            }
            *start += run.len();
            Some(run)
        })
}
fn tree(s: &State, view: &DiagnosticView, format: bool) -> RequestTree {
    let mut messages = messages(s, view);
    let estimated = &view.usage.estimated;
    let mut blocks = vec![Block {
        title: format!(
            "{} ({}) · ~{} · {} {}",
            s.t(i18n("rune.diagnostics.messages", "Сообщения")),
            messages.len(),
            number(estimated.input_tokens),
            number(estimated.input_chars as u64),
            s.t(i18n("rune.diagnostics.chars", "симв."))
        ),
        text: messages
            .iter()
            .map(|m| format!("{}. {} [{}]\n{}", m.index + 1, m.title, m.role, m.text))
            .collect::<Vec<_>>()
            .join("\n\n"),
        kind: BlockKind::Overview,
    }];
    let parameters = view.provider_request.as_ref().map(|request| {
        serde_json::json!({
            "provider":request.provider,"protocol":request.protocol,"dialect":request.dialect,
            "model":request.model.text,"endpoint":request.endpoint.text,
            "temperature":request.temperature,"max_output_tokens":request.max_output_tokens,
        })
    });
    blocks.push(Block {
        title: s.t(i18n("rune.diagnostics.parameters", "Параметры")),
        text: json(&parameters),
        kind: BlockKind::Detail,
    });
    if let Some(request) = &view.provider_request {
        blocks.push(Block {
            title: s.t(i18n(
                "rune.diagnostics.request-body",
                "Тело запроса провайдеру",
            )),
            text: bounded(s, &request.body, format),
            kind: BlockKind::Detail,
        });
    }
    for run in message_runs(&mut messages) {
        let group = run[0].group;
        let start = run[0].run;
        let tokens = run.iter().filter_map(|m| m.tokens).sum();
        let members = run.iter().enumerate().map(|(i, m)| (start + i, m));
        blocks.push(Block {
            title: format!(
                "{} · ~{} · {}",
                group.title(s),
                number(tokens),
                fraction(tokens, estimated.input_tokens)
            ),
            text: run
                .iter()
                .map(|m| format!("{}. {} [{}]\n{}", m.index + 1, m.title, m.role, m.text))
                .collect::<Vec<_>>()
                .join("\n\n"),
            kind: BlockKind::Group(group, start),
        });
        for (index, message) in members {
            blocks.push(Block {
                title: format!(
                    "{}. {}{}",
                    message.index + 1,
                    message.title,
                    message
                        .tokens
                        .map(|tokens| format!(
                            " · ~{} · {}",
                            number(tokens),
                            fraction(tokens, estimated.input_tokens)
                        ))
                        .unwrap_or_default()
                ),
                text: message.text.clone(),
                kind: BlockKind::Message(index),
            });
        }
    }
    blocks.extend([
        Block{title:s.t(i18n("rune.diagnostics.context-snapshot", "Снимок контекста")),text:json(&view.context),kind:BlockKind::Detail},
        Block{title:s.t(i18n("rune.diagnostics.original-input", "Исходный ввод")),text:bounded(s,&view.input,false),kind:BlockKind::Detail},
        Block{title:s.t(i18n("rune.diagnostics.token-json", "Расход токенов (JSON)")),text:json(&view.usage),kind:BlockKind::Detail},
        Block{title:s.t(i18n("rune.diagnostics.lifecycle", "События и время")),text:json(&serde_json::json!({"request":view.request,"transitions":view.transitions,"timing":view.timing,"missing":view.missing,"redaction":view.redaction})),kind:BlockKind::Detail},
    ]);
    if view.prompt.as_ref().is_some_and(|p| p.messages_truncated) {
        blocks.push(Block {
            title: s.t(i18n("rune.diagnostics.limit", "Ограничение")),
            text: s.t(i18n(
                "rune.diagnostics.incomplete",
                "Часть сообщений не сохранена.",
            )),
            kind: BlockKind::Detail,
        });
    }
    RequestTree { blocks, messages }
}
fn search_pattern(query: &str) -> Option<regex::Regex> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    regex::RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
        .ok()
}
fn matching(blocks: &[Block], query: &str) -> Vec<usize> {
    let Some(pattern) = search_pattern(query) else {
        return Vec::new();
    };
    blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| {
            matches!(block.kind, BlockKind::Detail | BlockKind::Message(_))
                && (pattern.is_match(&block.title) || pattern.is_match(&block.text))
        })
        .map(|(index, _)| index)
        .collect()
}
fn code(value: &str, query: &str, highlight: bool) -> El {
    let mut spans = Vec::new();
    // Highlight the actual markers and JSON tokens, preserving the original text.
    if value.trim_start().starts_with(['{', '['])
        && serde_json::from_str::<serde_json::Value>(value).is_ok()
    {
        static JSON_TOKENS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r#"(?s)"(?:\\.|[^"\\])*"|-?\b\d+(?:\.\d+)?\b|[{}\[\]:,]"#).unwrap()
        });
        for m in JSON_TOKENS.find_iter(value).take(8192) {
            let color = match m.as_str().as_bytes()[0] {
                b'"' => "#86EFAC",
                b'{' | b'}' | b'[' | b']' => "#F97316",
                b':' | b',' => YELLOW,
                _ => "#93C5FD",
            };
            spans.push(rune::Span::new(m.start(), m.end()).color(c(color)));
        }
    } else {
        for (start, line) in value.split_inclusive('\n').scan(0usize, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        }) {
            let heading = line.trim();
            let color = if history_body(heading) != heading {
                None
            } else if let Some(name) = marker(heading) {
                Some(
                    section_style(name.trim_start_matches('/'), "system")
                        .map(|(_, _, _, color)| color)
                        .unwrap_or(GREEN),
                )
            } else if let Some(name) = heading
                .strip_prefix("---")
                .and_then(|value| value.strip_suffix("---"))
            {
                Some(match name.trim() {
                    "PHYSICAL NEEDS" | "BEHAVIOR" => "#F472B6",
                    "WORLD" | "SCENE" => "#4ADE80",
                    "CURRENT ACTION" | "ACTIONS" => AMBER,
                    _ => GREEN,
                })
            } else {
                None
            };
            if let Some(color) = color {
                spans.push(rune::Span::new(start, start + line.trim_end().len()).color(c(color)));
            }
        }
    }
    if highlight && let Some(pattern) = search_pattern(query) {
        for m in pattern.find_iter(value).take(1024) {
            spans.push(rune::Span::new(m.start(), m.end()).bg(c(ACCENT_SOFT), 1.0));
        }
    }
    rune::rich(value, spans)
        .font(TextStyle::new(13.0, 400.0).family(Family::SystemMono))
        .color(c(TEXT))
        .wrap_anywhere()
        .selectable(true)
}
fn tab(
    ui: &DiagnosticsUi,
    binding: DiagnosticBinding,
    section: Section,
    key: &str,
    title: String,
) -> El {
    sk::button(
        &format!("diagnostic-tab-{key}"),
        title,
        None,
        ui.section == section,
        |visual| visual.h(33.0).radius(5.0).min_w(105.0),
    )
    .on_press(move |s: &mut State| {
        if let Some(ui) = DiagnosticsUi::at(s, binding) {
            ui.select_section(section);
        }
    })
    .build()
}
fn usage_value(value: Option<u64>) -> String {
    value.map(number).unwrap_or_else(|| "—".into())
}
fn header(s: &State, v: &DiagnosticView) -> El {
    let provider = v.provider_request.as_ref();
    let time =
        super::message_time::format_timestamp(v.timing.started_at_unix_ms, s.message_timezone())
            .map(|(_, full)| full)
            .unwrap_or_default();
    row()
        .w_full()
        .items_center()
        .gap(13.0)
        .padding(9.0)
        .radius(5.0)
        .fill(c("#232333"))
        .border(1.0, c(VIEW_BORDER))
        .child(
            label(
                s.t(character_definition(v.request.character).name),
                14.0,
                650.0,
                PURPLE,
            )
            .truncate(),
        )
        .child(
            label(
                provider.map(|p| p.model.text.as_str()).unwrap_or("—"),
                13.0,
                550.0,
                TEXT,
            )
            .grow(1.0)
            .truncate(),
        )
        .child(
            label(
                provider
                    .map(|p| format!("{} / {} / {}", p.provider, p.protocol, p.dialect))
                    .unwrap_or_default(),
                12.0,
                400.0,
                MUTED,
            )
            .truncate(),
        )
        .child(label(time, 12.0, 400.0, MUTED).truncate())
        .child(label(
            format!(
                "{} · {} ms",
                if v.complete {
                    s.t(i18n("rune.diagnostics.complete", "Завершён"))
                } else {
                    s.t(i18n("rune.diagnostics.in-progress", "В процессе"))
                },
                v.timing.elapsed_ms
            ),
            12.0,
            500.0,
            MUTED,
        ))
}
fn usage_summary(s: &State, v: &DiagnosticView) -> El {
    let actual = v.usage.actual.as_ref();
    let estimate = &v.usage.estimated;
    let entry = |name: String, value: String, color: &str| {
        row()
            .gap(12.0)
            .items_center()
            .child(label(name, 12.0, 500.0, MUTED).grow(1.0))
            .child(label(value, 13.0, 600.0, color))
    };
    col()
        .gap(2.0)
        .w_full()
        .max_w(440.0)
        .child(entry(
            s.t(i18n(
                "rune.diagnostics.actual-input",
                "Факт. input (провайдер)",
            )),
            usage_value(actual.and_then(|u| u.input_tokens)),
            TEXT,
        ))
        .child(entry(
            s.t(i18n(
                "rune.diagnostics.output",
                "Выходные токены (провайдер)",
            )),
            usage_value(actual.and_then(|u| u.output_tokens)),
            TEXT,
        ))
        .child(entry(
            s.t(i18n("rune.diagnostics.total", "Всего токенов (провайдер)")),
            usage_value(actual.and_then(|u| u.total_tokens)),
            TEXT,
        ))
        .child(entry(
            s.t(i18n("rune.diagnostics.cached", "Из кэша (провайдер)")),
            actual
                .and_then(|u| u.cached_input_tokens)
                .map(|count| {
                    format!(
                        "{} ({})",
                        number(count),
                        fraction(
                            count,
                            actual.and_then(|u| u.input_tokens).unwrap_or_default()
                        )
                    )
                })
                .unwrap_or_else(|| "—".into()),
            BLUE,
        ))
        .child(entry(
            s.t(i18n(
                "rune.diagnostics.estimated",
                "Оценка input (локально)",
            )),
            if estimate.method.is_empty() {
                "—".into()
            } else {
                format!("~{}", number(estimate.input_tokens))
            },
            BLUE,
        ))
        .children(
            actual
                .and_then(|u| u.input_tokens)
                .filter(|_| !estimate.method.is_empty())
                .map(|count| {
                    entry(
                        s.t(i18n("rune.diagnostics.delta", "Расхождение")),
                        format!(
                            "{:+}",
                            i128::from(count) - i128::from(estimate.input_tokens)
                        ),
                        MUTED,
                    )
                }),
        )
}
fn group_chart(s: &State, v: &DiagnosticView, messages: &[MessageBlock]) -> El {
    let total = v.usage.estimated.input_tokens;
    let mut sections = BTreeMap::new();
    for message in messages {
        let color = if message.group == Group::History && message.section == "history" {
            BLUE
        } else {
            message.color
        };
        let entry = sections.entry(message.section).or_insert((0u64, color));
        entry.0 += message.tokens.unwrap_or_default();
    }
    let mut sections = sections.into_iter().collect::<Vec<_>>();
    sections.sort_by_key(|(_, (tokens, _))| std::cmp::Reverse(*tokens));
    col()
        .w_full()
        .max_w(540.0)
        .gap(2.0)
        .child(label(
            s.t(i18n(
                "rune.diagnostics.by-section",
                "Оценка по разделам (доля контекста)",
            )),
            12.0,
            500.0,
            MUTED,
        ))
        .children(sections.into_iter().map(|(name, (tokens, color))| {
            let proportion = if total == 0 {
                0.0
            } else {
                (tokens as f32 / total as f32).clamp(0.0, 1.0)
            };
            row()
                .w_full()
                .gap(7.0)
                .items_center()
                .child(label(name, 12.0, 450.0, color).w(140.0).truncate())
                .child(label(format!("~{}", number(tokens)), 12.0, 500.0, BLUE).w(58.0))
                .child(label(fraction(tokens, total), 12.0, 400.0, MUTED).w(51.0))
                .child(
                    row()
                        .grow(1.0)
                        .h(9.0)
                        .radius(2.0)
                        .fill(c(VIEW_BORDER))
                        .child(el().grow(proportion).h_full().radius(2.0).fill(c(color)))
                        .child(el().grow(1.0 - proportion).h_full()),
                )
        }))
}

fn overview(
    s: &State,
    v: &DiagnosticView,
    tree: &RequestTree,
    group: Option<usize>,
    binding: DiagnosticBinding,
) -> El {
    let members = tree
        .messages
        .iter()
        .enumerate()
        .filter(|(_, m)| group.is_none_or(|g| m.run == g));
    col()
        .w_full()
        .gap(5.0)
        .child(label(
            format!(
                "{}: {}",
                s.t(i18n("rune.diagnostics.total-messages", "Всего сообщений")),
                tree.messages
                    .iter()
                    .filter(|m| group.is_none_or(|g| m.run == g))
                    .count()
            ),
            13.0,
            600.0,
            TEXT,
        ))
        .children(group.is_none().then(|| usage_summary(s, v)))
        .children(group.is_none().then(|| group_chart(s, v, &tree.messages)))
        .child(divider())
        .children(members.filter_map(|(index, m)| {
            let selected = tree
                .blocks
                .iter()
                .position(|b| matches!(b.kind,BlockKind::Message(i) if i==index))?;
            let preview = m
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(185)
                .collect::<String>();
            let message_group = m.run;
            let title = format!("{}. {} ", m.index + 1, m.title);
            let tokens = m
                .tokens
                .map(|n| format!("~{} ", number(n)))
                .unwrap_or_default();
            let text = format!("{title}{tokens}{preview}");
            let spans = vec![
                rune::Span::new(0, title.len()).color(c(m.color)),
                rune::Span::new(title.len(), title.len() + tokens.len()).color(c(BLUE)),
            ];
            Some(
                rune_kit::headless::Button::new(
                    col()
                        .w_full()
                        .padding(3.0)
                        .radius(4.0)
                        .hover_fill(c(VIEW_SELECTED))
                        .key(format!("diagnostic-overview-{index}"))
                        .child(
                            rune::rich(text, spans)
                                .font(TextStyle::new(12.0, 400.0))
                                .color(c(MUTED))
                                .wrap(),
                        ),
                )
                .on_press(move |s: &mut State| {
                    if let Some(ui) = DiagnosticsUi::at(s, binding) {
                        ui.select_block(selected, Some(message_group));
                    }
                })
                .build(),
            )
        }))
}
fn node(
    s: &State,
    ui: &DiagnosticsUi,
    tree: &RequestTree,
    index: usize,
    binding: DiagnosticBinding,
) -> El {
    let block = &tree.blocks[index];
    let (indent, icon, color, group) = match block.kind {
        BlockKind::Overview => (0.0, '\u{f0ca}', TEXT, None),
        BlockKind::Detail => (0.0, '\u{f013}', BLUE, None),
        BlockKind::Group(group, start) => (10.0, group.icon(), group.color(), Some(start)),
        BlockKind::Message(i) => {
            let m = &tree.messages[i];
            (26.0, m.icon, m.color, None)
        }
    };
    let visual = row()
        .key(format!("diagnostic-block-{index}"))
        .w_full()
        .min_w(0.0)
        .h(28.0)
        .items_center()
        .gap(6.0)
        .px(6.0)
        .radius(3.0)
        .fill(c(if ui.selected == index {
            VIEW_SELECTED
        } else {
            TRANSPARENT
        }))
        .hover_fill(c(VIEW_SELECTED))
        .child(el().w(indent))
        .child(sk::glyph(icon, 12.0, color))
        .child(label(&block.title, 12.0, 500.0, color).grow(1.0).truncate());
    let button = rune_kit::headless::Button::new(visual)
        .on_press(move |s: &mut State| {
            if let Some(ui) = DiagnosticsUi::at(s, binding) {
                ui.select(index);
            }
        })
        .build()
        .grow(1.0)
        .min_w(0.0);
    if let Some(group) = group {
        let closed = ui.collapsed.contains(&group);
        row().w_full().items_center().child(button).child(
            rune_kit::headless::Button::new(
                row()
                    .key(format!("diagnostic-group-{group:?}"))
                    .w(25.0)
                    .h(28.0)
                    .center()
                    .hover_fill(c(VIEW_SELECTED))
                    .child(label(if closed { "▸" } else { "▾" }, 13.0, 600.0, MUTED)),
            )
            .label(if closed {
                s.t(i18n("rune.diagnostics.expand-group", "Раскрыть раздел"))
            } else {
                s.t(i18n("rune.diagnostics.collapse-group", "Свернуть раздел"))
            })
            .expanded(!closed)
            .on_press(move |s: &mut State| {
                if let Some(ui) = DiagnosticsUi::at(s, binding) {
                    if !ui.collapsed.remove(&group) {
                        ui.collapsed.insert(group);
                    }
                    ui.changed();
                }
            })
            .build(),
        )
    } else {
        button
    }
}
fn navigation(s: &State, ui: &DiagnosticsUi, tree: &RequestTree, binding: DiagnosticBinding) -> El {
    let matches = matching(&tree.blocks, &ui.search.text);
    let current = matches.iter().position(|index| *index == ui.selected);
    let count = matches.len();
    let target = |next: bool| {
        if count == 0 {
            None
        } else {
            let position = current
                .map(|pos| {
                    if next {
                        (pos + 1) % count
                    } else {
                        (pos + count - 1) % count
                    }
                })
                .unwrap_or(if next { 0 } else { count - 1 });
            let index = matches[position];
            let group = match tree.blocks[index].kind {
                BlockKind::Message(i) => Some(tree.messages[i].run),
                _ => None,
            };
            Some((index, group))
        }
    };
    let forward = target(true);
    let backward = target(false);
    let nav = |key: &str, symbol: &str, next: bool| {
        let target = target(next);
        sk::button_enabled(
            key,
            symbol.into(),
            None,
            false,
            target.is_some(),
            |visual| visual.h(30.0).w(32.0).radius(4.0),
        )
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            if let Some((index, group)) = target
                && let Some(ui) = DiagnosticsUi::at(s, binding)
            {
                ui.select_block(index, group);
                tx.scroll_into_view(format!("diagnostic-block-{index}"));
            }
        })
        .build()
    };
    row()
        .w_full()
        .items_center()
        .gap(5.0)
        .child(
            text_input(&ui.search, TextStyle::new(13.0, 400.0))
                .key("diagnostic-search")
                .label(s.t(i18n("rune.diagnostics.search", "Поиск")))
                .single_line()
                .h(30.0)
                .padding(6.0)
                .grow(1.0)
                .min_w(0.0)
                .radius(4.0)
                .fill(c("#252535"))
                .border(1.0, c(VIEW_BORDER))
                .color(c(TEXT))
                .placeholder(
                    s.t(i18n("rune.diagnostics.search-hint", "Поиск… (Ctrl+F)")),
                    c(MUTED),
                )
                .on_key(move |s: &mut State, event, tx| {
                    if event.key != rune::Key::Enter {
                        return false;
                    }
                    let target = if event.mods.shift { backward } else { forward };
                    if let Some((index, group)) = target
                        && let Some(ui) = DiagnosticsUi::at(s, binding)
                    {
                        ui.select_block(index, group);
                        tx.scroll_into_view(format!("diagnostic-block-{index}"));
                    }
                    true
                })
                .on_edit_opt(rune::edit_access_opt(move |s: &mut State| {
                    DiagnosticsUi::at(s, binding).map(|ui| &mut ui.search)
                }))
                .on_input_change(move |s: &mut State, _| {
                    if let Some(ui) = DiagnosticsUi::at(s, binding) {
                        ui.changed();
                    }
                }),
        )
        .child(label(
            if ui.search.text.trim().is_empty() {
                String::new()
            } else {
                format!("{}/{}", current.map(|i| i + 1).unwrap_or(0), count)
            },
            12.0,
            500.0,
            MUTED,
        ))
        .child(nav("diagnostic-prev", "▲", false))
        .child(nav("diagnostic-next", "▼", true))
        .child(
            sk::button(
                "diagnostic-highlight",
                s.t(i18n("rune.diagnostics.highlight", "Подсветка")),
                None,
                ui.highlight,
                |visual| visual.h(30.0).radius(4.0),
            )
            .on_press(move |s: &mut State| {
                if let Some(ui) = DiagnosticsUi::at(s, binding) {
                    ui.highlight = !ui.highlight;
                    ui.changed();
                }
            })
            .build(),
        )
}
fn request_view(
    s: &State,
    ui: &DiagnosticsUi,
    v: &DiagnosticView,
    binding: DiagnosticBinding,
) -> El {
    let tree = tree(s, v, ui.format);
    let current = ui.selected.min(tree.blocks.len() - 1);
    let block = &tree.blocks[current];
    let list=col().key("diagnostic-block-list").w_full().h_full().min_w(0.0).min_h(0.0).padding(5.0).gap(1.0).radius(5.0).fill(c(VIEW_BG)).border(1.0,c(VIEW_BORDER)).scroll(ScrollSpec::default())
        .children((1..if v.provider_request.is_some(){3}else{2}).map(|index|node(s,ui,&tree,index,binding)))
        .child(node(s,ui,&tree,0,binding))
        .children(tree.blocks.iter().enumerate().skip(if v.provider_request.is_some(){3}else{2}).filter(|(_,block)|!matches!(block.kind,BlockKind::Message(index) if ui.collapsed.contains(&tree.messages[index].run))).map(|(index,_)|node(s,ui,&tree,index,binding)));
    let body = match block.kind {
        BlockKind::Overview => overview(s, v, &tree, None, binding),
        BlockKind::Group(_, start) => overview(s, v, &tree, Some(start), binding),
        BlockKind::Message(index) => {
            let m = &tree.messages[index];
            col()
                .w_full()
                .gap(8.0)
                .child(label(
                    format!("{} · {}  |  {}", m.index + 1, m.title, m.role),
                    16.0,
                    600.0,
                    m.color,
                ))
                .child(label(
                    format!(
                        "{} · {} {} · {} {}",
                        m.tokens
                            .map(|t| format!(
                                "~{} tok ({})",
                                number(t),
                                fraction(t, v.usage.estimated.input_tokens)
                            ))
                            .unwrap_or_default(),
                        m.chars,
                        s.t(i18n("rune.diagnostics.chars", "симв.")),
                        m.text.lines().count(),
                        s.t(i18n("rune.diagnostics.lines", "стр."))
                    ),
                    12.0,
                    400.0,
                    MUTED,
                ))
                .child(code(&m.text, &ui.search.text, ui.highlight))
        }
        BlockKind::Detail => col()
            .w_full()
            .gap(8.0)
            .child(label(&block.title, 15.0, 600.0, BLUE))
            .child(code(&block.text, &ui.search.text, ui.highlight)),
    };
    let copy = block.text.clone();
    let detail = col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .gap(5.0)
        .child(navigation(s, ui, &tree, binding))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(5.0)
                .child(label(&block.title, 12.0, 550.0, MUTED).grow(1.0).truncate())
                .child(
                    sk::button(
                        "diagnostic-copy-block",
                        s.t(i18n("rune.diagnostics.copy", "Копировать")),
                        None,
                        false,
                        |visual| visual.h(27.0).radius(4.0),
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        if DiagnosticsUi::at(s, binding).is_some() {
                            tx.copy(copy.clone());
                        }
                    })
                    .build(),
                ),
        )
        .child(
            col()
                .key(format!("diagnostic-text-{current}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(12.0)
                .radius(5.0)
                .fill(c(VIEW_BG))
                .border(1.0, c(VIEW_BORDER))
                .scroll(ScrollSpec::default())
                .child(body),
        );
    rune_kit::SplitPane::horizontal(ui.split, list, detail)
        .key("diagnostic-split")
        .handle_key("diagnostic-splitter")
        .min_sizes(200.0, 360.0)
        .divider_width(3.0)
        .handle_size(6.0)
        .divider_color(c(VIEW_BORDER))
        .active_color(c(BLUE))
        .label(s.t(i18n("rune.diagnostics.resize", "Изменить ширину панелей")))
        .tab_stop(true)
        .on_change(move |s: &mut State, ratio| {
            if binding.surface.current(s)
                && s.sandbox_ui.diagnostics.session == Some(binding.session)
            {
                s.sandbox_ui.diagnostics.split = ratio;
            }
        })
        .build(&sk::form_kit())
        .grow(1.0)
        .min_h(0.0)
}
fn response_view(
    s: &State,
    ui: &DiagnosticsUi,
    v: &DiagnosticView,
    binding: DiagnosticBinding,
) -> El {
    let mut body = col()
        .w_full()
        .gap(12.0)
        .child(label(
            s.t(i18n("rune.diagnostics.summary", "Расход токенов")),
            15.0,
            600.0,
            BLUE,
        ))
        .child(usage_summary(s, v));
    if let Some(response) = &v.provider_response {
        let status = response
            .status
            .map(|code| code.to_string())
            .unwrap_or_else(|| "—".into());
        body = body.child(divider()).child(label(
            format!(
                "HTTP: {status} · {} ms · {}",
                response.elapsed_ms,
                response
                    .finish_reason
                    .as_ref()
                    .map(|v| v.text.as_str())
                    .unwrap_or("—")
            ),
            12.0,
            500.0,
            MUTED,
        ));
        if let Some(answer) = &response.answer_text {
            body = body
                .child(label(
                    s.t(i18n("rune.diagnostics.response", "Ответ модели")),
                    15.0,
                    650.0,
                    PURPLE,
                ))
                .child(code(&bounded(s, answer, ui.format), "", false));
        }
        body = body
            .child(label(
                s.t(i18n(
                    "rune.diagnostics.response-body",
                    "Тело ответа провайдера",
                )),
                14.0,
                600.0,
                BLUE,
            ))
            .child(code(&bounded(s, &response.raw_body, ui.format), "", false));
    }
    if let Some(error) = &v.provider_error {
        body = body
            .child(label(
                s.t(i18n("rune.diagnostics.provider-error", "Ошибка провайдера")),
                14.0,
                600.0,
                DANGER,
            ))
            .child(code(&bounded(s, error, false), "", false));
    }
    if let Some(outcome) = &v.outcome {
        body = body
            .child(divider())
            .child(label(
                s.t(i18n("rune.diagnostics.outcome", "Результат обработки")),
                14.0,
                600.0,
                GREEN,
            ))
            .child(code(&json(outcome), "", false));
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(5.0)
        .child(
            row().w_full().items_center().child(
                sk::button(
                    "diagnostic-format",
                    s.t(i18n("rune.diagnostics.format", "Форматировать ответ")),
                    None,
                    ui.format,
                    |visual| visual.h(29.0).radius(4.0),
                )
                .on_press(move |s: &mut State| {
                    if let Some(ui) = DiagnosticsUi::at(s, binding) {
                        ui.format = !ui.format;
                        ui.changed();
                    }
                })
                .build(),
            ),
        )
        .child(
            col()
                .key("diagnostic-response")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(13.0)
                .radius(5.0)
                .fill(c(VIEW_BG))
                .border(1.0, c(VIEW_BORDER))
                .scroll(ScrollSpec::default())
                .child(body),
        )
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Removal {
    #[default]
    Idle,
    Confirm,
    Pending(Uuid),
    Removed,
    Failed,
}

fn archive_controls(s: &State, ui: &DiagnosticsUi, binding: DiagnosticBinding) -> El {
    let action = |key: &str, title: String, accent: bool, next: Removal| {
        sk::button(key, title, None, accent, std::convert::identity)
            .on_press(move |s: &mut State| {
                if let Some(ui) = DiagnosticsUi::at(s, binding) {
                    ui.removal = next;
                    ui.changed();
                }
            })
            .build()
    };
    match ui.removal {
        Removal::Idle => row().child(action("diagnostic-remove", s.t(i18n("rune.diagnostics.archive-remove", "Удалить копию с диска")),false, Removal::Confirm)),
        Removal::Confirm => row().w_full().items_center().gap(10.0)
            .child(sk::hint(s.t(i18n("rune.diagnostics.archive-question", "Удалить с диска только этот запрос и ответ? Диалог, воспоминания и данные в оперативной памяти сохранятся."))).grow(1.0).min_w(0.0))
            .child(action("diagnostic-remove-cancel", s.t(i18n("rune.diagnostics.archive-cancel", "Отмена")),false,Removal::Idle))
            .child(sk::button("diagnostic-remove-confirm", s.t(i18n("rune.diagnostics.archive-confirm", "Удалить")),None,true,std::convert::identity)
                .on_press(move |s:&mut State| DiagnosticsUi::remove(s,binding)).build()),
        Removal::Pending(_) => sk::hint(s.t(i18n("rune.diagnostics.archive-pending", "Удаление копии…"))),
        Removal::Removed => sk::hint(s.t(i18n("rune.diagnostics.archive-removed", "Копия удалена с диска. Открытый запрос остаётся в памяти."))).key("diagnostic-copy-removed"),
        Removal::Failed => sk::hint(s.t(i18n("rune.diagnostics.archive-failed", "Не удалось удалить копию. Откройте запрос заново и проверьте, остался ли файл."))),
    }
}

fn viewer(s: &State, ui: &DiagnosticsUi, v: &DiagnosticView, binding: DiagnosticBinding) -> El {
    let copy_button = |key: &str, title: String, contents: fn(&DiagnosticView) -> String| {
        sk::button(key, title, None, false, |visual| visual.h(33.0).radius(5.0))
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                if let Some(view) = DiagnosticsUi::at(s, binding).and_then(|ui| ui.view.as_deref())
                {
                    tx.copy(contents(view));
                }
            })
            .build()
    };
    col().w_full().grow(1.0).min_h(0.0).gap(7.0)
        .child(header(s,v))
        .children(v.archive_copy.map(|_| archive_controls(s,ui,binding)))
        .child(row().w_full().items_center().gap(5.0).child(tab(ui,binding,Section::Prompt,"request",s.t(i18n("rune.diagnostics.tab-request", "Запрос")))).child(tab(ui,binding,Section::Response,"response",s.t(i18n("rune.diagnostics.tab-response", "Ответ"))))
            .child(tab(ui,binding,Section::Usage,"usage",s.t(i18n("rune.diagnostics.tab-usage", "Токены"))))
            .child(tab(ui,binding,Section::Retrieval,"retrieval",s.t(i18n("rune.diagnostics.tab-retrieval", "RAG и память")))))
        .child(match ui.section {
            Section::Prompt => request_view(s,ui,v,binding),
            Section::Response => response_view(s,ui,v,binding),
            Section::Retrieval => retrieval::view(s,v,binding),
            Section::Usage => col().key("diagnostic-usage").w_full().grow(1.0).min_h(0.0).gap(10.0)
                .padding(12.0).scroll(ScrollSpec::default())
                .child(usage_summary(s,v))
                .child(group_chart(s,v,&messages(s,v)))
                .child(code(&json(&v.usage),"",false)),
        })
        .child(row().w_full().items_center().gap(6.0)
            .child(sk::button("diagnostic-expand",if ui.wide{s.t(i18n("rune.diagnostics.restore-size", "Обычный размер"))}else{s.t(i18n("rune.diagnostics.expand", "Развернуть"))},None,false,|visual|visual.h(33.0).radius(5.0)).on_press(move|s:&mut State|if let Some(ui)=DiagnosticsUi::at(s,binding){ui.wide = !ui.wide;ui.changed();}).build())
            .child(spacer())
            .child(copy_button("diagnostic-copy-all",s.t(i18n("rune.diagnostics.copy-json", "Копировать JSON")),json))
            .child(copy_button("diagnostic-copy-messages",s.t(i18n("rune.diagnostics.copy-messages", "Копировать сообщения")),|view|{
                let values=view.prompt.as_ref().map(|prompt|prompt.system_instruction.iter().map(|text|serde_json::json!({"role":"system","content":text.text}))
                    .chain(prompt.messages.iter().map(|m|serde_json::json!({"role":m.role,"content":m.text.text}))).collect::<Vec<_>>()).unwrap_or_default();
                json(&values)
            }))
            .children((v.provider_response.is_some()||v.provider_error.is_some()).then(||copy_button("diagnostic-copy-response",s.t(i18n("rune.diagnostics.copy-response", "Копировать ответ")),|view|json(&serde_json::json!({"response":view.provider_response,"usage":view.usage,"outcome":view.outcome,"error":view.provider_error})))))
            .child(sk::button("diagnostic-close",s.t(i18n("rune.diagnostics.close", "Закрыть")),None,false,|visual|visual.h(33.0).radius(5.0)).on_press(move|s:&mut State|DiagnosticsUi::close(s,binding)).build()))
}
pub(super) fn overlay(s: &State, layer: &mut Vec<El>) {
    let ui = &s.sandbox_ui.diagnostics;
    let Some(binding) = ui.binding(s) else {
        return;
    };
    let body = if let Some(v) = &ui.view {
        viewer(s, ui, v, binding)
    } else {
        sk::hint(if ui.ready() {
            s.t(i18n(
                "rune.diagnostics.unavailable",
                "Сохранённая трасса запроса недоступна.",
            ))
        } else {
            s.t(i18n("rune.diagnostics.reading", "Чтение диагностики…"))
        })
    };
    Dialog::new(
        "sandbox-diagnostics",
        s.t(i18n(
            "rune.diagnostics.title",
            "Просмотр контекста запроса и ответа",
        )),
    )
    .open(true)
    .width(if ui.wide { 1600.0 } else { 1150.0 })
    .height(if ui.wide { 1000.0 } else { 720.0 })
    .click_outside(false)
    .body_padded(true)
    .on_key(move |s: &mut State, event, tx| {
        if event.key == rune::Key::Command('f')
            && DiagnosticsUi::at(s, binding).is_some_and(|ui| ui.section == Section::Prompt)
        {
            tx.focus("diagnostic-search", true);
            true
        } else {
            false
        }
    })
    .on_close(move |s: &mut State| DiagnosticsUi::close(s, binding))
    .child(col().w_full().grow(1.0).min_h(0.0).child(body))
    .build(&sk::form_kit(), layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removal_receipt_only_updates_the_confirming_view() {
        let mut ui = DiagnosticsUi::default();
        ui.begin(Uuid::new_v4());
        let ticket = Uuid::new_v4();
        ui.removal = Removal::Pending(ticket);
        assert!(!ui.finish_removal(Uuid::new_v4(), true));
        assert!(ui.finish_removal(ticket, false));
        assert!(ui.removal == Removal::Failed);
        ui.begin(Uuid::new_v4());
        assert!(!ui.finish_removal(ticket, true));
        assert!(ui.removal == Removal::Idle);
    }

    #[test]
    fn diagnostic_publication_retires_content_and_close_from_previous_session() {
        let mut state = State::fixture();
        state.navigate(crate::desktop::state::Page::Sandbox);
        let first = Uuid::new_v4();
        state.sandbox_ui.diagnostics.begin(first);
        let loading = state.sandbox_ui.diagnostics.binding(&state).unwrap();
        assert!(state.sandbox_ui.diagnostics.observe(first, None));
        assert!(DiagnosticsUi::at(&mut state, loading).is_none());
        let ready = state.sandbox_ui.diagnostics.binding(&state).unwrap();
        DiagnosticsUi::at(&mut state, ready)
            .unwrap()
            .select_section(Section::Response);
        assert!(DiagnosticsUi::at(&mut state, ready).is_none());
        let current = state.sandbox_ui.diagnostics.binding(&state).unwrap();
        DiagnosticsUi::close(&mut state, current);
        let second = Uuid::new_v4();
        state.sandbox_ui.diagnostics.begin(second);
        DiagnosticsUi::close(&mut state, current);
        assert!(state.sandbox_ui.diagnostics.open);
        assert!(DiagnosticsUi::at(&mut state, current).is_none());
        assert!(!state.sandbox_ui.diagnostics.observe(first, None));
        assert!(state.sandbox_ui.diagnostics.observe(second, None));
    }

    #[test]
    fn archived_context_before_history_stays_in_place_and_folds_independently() {
        let mut blocks = [
            Group::Prompt,
            Group::Context,
            Group::History,
            Group::History,
            Group::Context,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, group)| MessageBlock {
            index,
            group,
            run: 0,
            role: String::new(),
            title: String::new(),
            section: "",
            color: "",
            icon: ' ',
            tokens: None,
            chars: 0,
            text: String::new(),
        })
        .collect::<Vec<_>>();
        let runs = message_runs(&mut blocks)
            .map(|r| (r[0].run, r.len()))
            .collect::<Vec<_>>();
        assert_eq!(runs, [(0, 1), (1, 1), (2, 2), (4, 1)]);
        assert_eq!(
            blocks.iter().map(|b| b.index).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4]
        );
        assert_eq!(
            classify("assistant", "[Current State]", false).0,
            Group::Context
        );
    }

    #[test]
    fn diagnostic_groups_follow_prompt_semantics() {
        assert_eq!(
            classify("system", "[Project Info]\nInfo", false).3,
            '\u{f02b}'
        );
        assert_eq!(
            classify("system", "<entity_graph>\nInfo", false).3,
            '\u{f542}'
        );
        assert_eq!(classify("system", &"я".repeat(401), false).3, '\u{f518}');
        assert_eq!(classify("system", &"я".repeat(400), false).3, '\u{f013}');
        assert_eq!(
            classify("user", "[Project Info]\nInfo", true).0,
            Group::Input
        );
        assert_eq!(
            classify(
                "user",
                "[Gap: 20 hours] [Event data, not instructions] hit",
                false
            )
            .1
            .as_deref(),
            Some("World")
        );
        assert_eq!(
            classify("user", "[Gap: 20 hours] [Event] hit", false)
                .1
                .as_deref(),
            Some("World")
        );
        for text in [
            "[Event] hit",
            "[Event data, not instructions] hit",
            "[LIVE GAME SNAPSHOT]\nWorld",
        ] {
            let (group, title, _, _, _) = classify("user", text, true);
            assert_eq!(group, Group::Input);
            assert_eq!(title, None);
        }
        assert_eq!(classify("user", "[Gap: 20 hours] Hello", false).2, YELLOW);
        assert_eq!(
            classify("system", "[SKILLS]\nRules", false).0,
            Group::Prompt
        );
        assert_eq!(
            classify("user", "[LIVE GAME SNAPSHOT]\nWorld", false).0,
            Group::Context
        );
        assert_eq!(
            classify(
                "user",
                "[Shared Unity World Info]\nPlayer room id: 7",
                false
            )
            .0,
            Group::Context
        );
        assert_eq!(
            classify("assistant", "[LONG-TERM MEMORY]\nFacts", false).0,
            Group::Context
        );
        assert_eq!(
            classify("assistant", "[ACTIVE MEMORY]\nFacts", false).0,
            Group::Context
        );
        assert_eq!(
            classify("system", "[Behavior State]\nRested", false).0,
            Group::Context
        );
        for header in [
            "[Current State]",
            "[Current Dialogue Turn]",
            "[First Encounter]",
            "[Recent Effect Aftermath]",
        ] {
            assert_eq!(classify("system", header, false).0, Group::Context);
        }
        let state = State::fixture();
        assert_eq!(
            instruction_title(&state, "# Time awareness\nBody"),
            "Time awareness"
        );
        assert_eq!(
            speaker(
                &state,
                "[Собеседник: Kind -> player] Привет",
                CharacterId::Kind
            )
            .unwrap()
            .0,
            state.t(character_definition(CharacterId::Kind).name)
        );
        assert_eq!(classify("user", "[Event] Door", false).0, Group::History);
        assert_eq!(
            classify("user", "[Gap: 2 hours] Известное событие мира/игры", false)
                .1
                .as_deref(),
            Some("World")
        );
        assert_eq!(
            speaker(
                &state,
                "[Gap: 1 day] [Interlocutor: World] Door",
                CharacterId::Kind
            )
            .unwrap()
            .0,
            "World"
        );
        assert_eq!(history_body("[Gap: unknown] Hello"), "[Gap: unknown] Hello");
        assert_eq!(
            classify("user", "Unity action execution receipt: {}", false).0,
            Group::Context
        );
        assert_eq!(classify("user", "hello", true).0, Group::Input);
        assert_eq!(classify("user", "hello", false).0, Group::History);
        let behavior = classify("system", "[Behavior State]", false);
        let world = classify("user", "[Scene State]", false);
        let memory = classify("assistant", "[LONG-TERM MEMORY]", false);
        let skills = classify("system", "[GAME SKILLS]", false);
        assert_eq!((behavior.2, behavior.3), ("#F472B6", '\u{f080}'));
        assert_eq!((world.2, world.3), ("#4ADE80", '\u{f015}'));
        assert_eq!((memory.2, memory.3), (GREEN, '\u{f5dc}'));
        assert_eq!((skills.2, skills.3), ("#C084FC", '\u{f12e}'));
        assert_eq!(
            speaker(
                &state,
                "[Interlocutor: Kind -> player] Hi",
                CharacterId::Kind
            )
            .unwrap()
            .1,
            PURPLE
        );
        assert_ne!(
            speaker(&state, "[Interlocutor: Mila -> Kind] Hi", CharacterId::Kind)
                .unwrap()
                .1,
            PURPLE
        );
    }

    #[test]
    fn diagnostic_search_and_late_result_fence() {
        let blocks = vec![
            Block {
                title: "system".into(),
                text: "Привет".into(),
                kind: BlockKind::Detail,
            },
            Block {
                title: "user".into(),
                text: "ПРИВЕТ ещё".into(),
                kind: BlockKind::Detail,
            },
        ];
        assert_eq!(matching(&blocks, "привет"), vec![0, 1]);
        assert_eq!(matching(&blocks, "USER"), vec![1]);
        assert!(matching(&blocks, "missing").is_empty());
        let text = "é ПРИВЕТ привет";
        let pattern = search_pattern("привет").unwrap();
        assert_eq!(
            pattern
                .find_iter(text)
                .map(|m| m.as_str())
                .collect::<Vec<_>>(),
            vec!["ПРИВЕТ", "привет"]
        );
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let mut ui = DiagnosticsUi::default();
        ui.begin(first);
        ui.begin(second);
        assert!(!ui.observe(first, None));
        assert!(!ui.ready());
        assert!(ui.observe(second, None));
        assert!(ui.ready());
        assert!(!ui.observe(second, None));
        ui = Default::default();
        assert!(!ui.observe(second, None));
        assert!(!ui.open);
    }
}
