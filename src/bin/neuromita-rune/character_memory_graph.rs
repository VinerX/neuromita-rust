//! Read-only graph browser over the character-owned snapshot.
use super::{settings_kit as sk, state::State, theme::*};
use neuromita::localization::i18n;
use neuromita::{
    character::CharacterMemorySnapshot,
    memory::MemoryRelation,
    presentation::memory_graph::{GraphEdge, GraphPage, PAGE_EDGES},
};
use rune::{El, ScrollSpec, Shape, TextEdit, col, el, row};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};
use uuid::Uuid;

const WIDTH: f32 = 560.0;
const HEIGHT: f32 = 284.0;
const NODE_W: f32 = 120.0;
const NODE_H: f32 = 32.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Scope {
    instance: Uuid,
    generation: u64,
    navigation: u64,
}

pub(super) enum FilterIntent {
    Search,
    All,
    Neighbours(String),
}

pub(super) struct GraphBrowser {
    instance: Uuid,
    generation: u64,
    page: GraphPage,
    geometry: GraphGeometry,
    query: TextEdit,
    applied: String,
    focus: Option<String>,
    selected: Option<String>,
    edge: Option<MemoryRelation>,
    zoom: f32,
    as_of: u64,
}
impl GraphBrowser {
    pub fn new(snapshot: &CharacterMemorySnapshot) -> Self {
        let as_of = now();
        let page = GraphPage::from_snapshot(snapshot, as_of, "", None, 0);
        let geometry = GraphGeometry::new(&page);
        Self {
            instance: Uuid::new_v4(),
            generation: 0,
            page,
            geometry,
            query: TextEdit::new(""),
            applied: String::new(),
            focus: None,
            selected: None,
            edge: None,
            zoom: 1.0,
            as_of,
        }
    }
    pub fn refresh(&mut self, snapshot: &CharacterMemorySnapshot) {
        self.as_of = now();
        let selected = self.selected.take();
        let edge = self.edge.take();
        self.rebuild(snapshot, 0);
        self.selected = selected.filter(|name| self.geometry.names.contains(name));
        self.edge = edge.filter(|relation| self.page.edges.iter().any(|e| &e.relation == relation));
    }
    pub(super) fn scope(&self, navigation: u64) -> Scope {
        Scope {
            instance: self.instance,
            generation: self.generation,
            navigation,
        }
    }
    fn selected_edge(&self) -> Option<&GraphEdge> {
        let relation = self.edge.as_ref()?;
        self.page.edges.iter().find(|e| &e.relation == relation)
    }
    fn select_edge(&mut self, relation: &MemoryRelation) {
        if self
            .selected
            .as_ref()
            .is_some_and(|n| n != &relation.subject && n != &relation.object)
        {
            return;
        }
        if self.edge.as_ref() != Some(relation)
            && self.page.edges.iter().any(|e| &e.relation == relation)
        {
            self.edge = Some(relation.clone());
            self.advance();
        }
    }
    fn select_node(&mut self, name: &str) {
        if self.geometry.names.iter().any(|n| n == name)
            && (self.selected.as_deref() != Some(name) || self.edge.is_some())
        {
            self.selected = Some(name.to_owned());
            self.edge = None;
            self.advance();
        }
    }
    fn clear_edge(&mut self) {
        if self.edge.take().is_some() {
            self.advance();
        }
    }
    fn advance(&mut self) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("graph generation exhausted");
    }
    fn filter(&mut self, snapshot: &CharacterMemorySnapshot, revision: u64, intent: FilterIntent) {
        if self.query.content_revision() != revision {
            return;
        }
        match intent {
            FilterIntent::Search => self.applied = self.query.text.trim().to_owned(),
            FilterIntent::All => {
                self.focus = None;
                self.query.replace_text("");
                self.applied.clear();
            }
            FilterIntent::Neighbours(name) => {
                if self.selected.as_ref() != Some(&name) {
                    return;
                }
                self.focus = Some(name);
                self.query.replace_text("");
                self.applied.clear();
            }
        }
        self.rebuild(snapshot, 0);
    }
    fn rebuild(&mut self, snapshot: &CharacterMemorySnapshot, offset: usize) {
        let page = GraphPage::from_snapshot(
            snapshot,
            self.as_of,
            &self.applied,
            self.focus.as_deref(),
            offset,
        );
        if !GraphGeometry::same_topology(&self.page, &page) {
            self.geometry = GraphGeometry::new(&page);
        }
        self.page = page;
        self.advance();
        self.edge = None;
        self.selected = None;
    }
    #[cfg(test)]
    pub fn page(&self) -> &GraphPage {
        &self.page
    }
    #[cfg(test)]
    pub fn geometry_id(&self) -> usize {
        self.geometry.positions.as_ptr() as usize
    }
    #[cfg(test)]
    pub(super) fn selected_relation(&self) -> Option<&MemoryRelation> {
        self.edge.as_ref()
    }
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn change(
    s: &mut State,
    scope: Scope,
    f: impl FnOnce(&mut GraphBrowser, &CharacterMemorySnapshot),
) {
    if let Some((graph, snapshot)) = s.memory_graph_at(scope) {
        f(graph, snapshot);
    }
}
impl State {
    pub(super) fn select_graph_edge_at(&mut self, scope: Scope, relation: &MemoryRelation) {
        change(self, scope, |g, _| g.select_edge(relation));
    }
    pub(super) fn graph_filter_at(&mut self, scope: Scope, revision: u64, intent: FilterIntent) {
        change(self, scope, |g, snapshot| {
            g.filter(snapshot, revision, intent)
        });
    }
    pub(super) fn graph_query_at(&mut self, scope: Scope) -> Option<&mut TextEdit> {
        Some(&mut self.memory_graph_at(scope)?.0.query)
    }
}
fn encode_key(value: &str) -> String {
    let mut result = String::with_capacity(value.len() * 2);
    for b in value.bytes() {
        write!(&mut result, "{b:02x}").expect("writing a String");
    }
    result
}
pub(super) fn node_key(name: &str) -> String {
    format!("memory-graph-node-{}", encode_key(name))
}
pub(super) fn edge_key(relation: &MemoryRelation) -> String {
    format!(
        "memory-graph-edge-{}-{}-{}",
        encode_key(&relation.subject),
        encode_key(&relation.predicate),
        encode_key(&relation.object)
    )
}
fn nodes(page: &GraphPage) -> Vec<String> {
    page.edges
        .iter()
        .flat_map(|e| [&e.relation.subject, &e.relation.object])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .cloned()
        .collect()
}
fn layout(page: &GraphPage, names: &[String]) -> Vec<[f32; 2]> {
    let n = names.len();
    if n == 0 {
        return vec![];
    }
    if n == 1 {
        return vec![[WIDTH / 2.0, HEIGHT / 2.0]];
    }
    if n <= 6 {
        return (0..n)
            .map(|i| {
                let a = std::f32::consts::TAU * i as f32 / n as f32 - std::f32::consts::FRAC_PI_2;
                [
                    WIDTH / 2.0 + a.cos() * 188.0,
                    HEIGHT / 2.0 + a.sin() * 100.0,
                ]
            })
            .collect();
    }
    let columns = n.min(4);
    let rows = n.div_ceil(columns);
    let mut positions = (0..n)
        .map(|i| {
            [
                70.0 + (WIDTH - 140.0) * (i % columns) as f32 / (columns - 1) as f32,
                35.0 + (HEIGHT - 92.0) * (i / columns) as f32 / (rows - 1) as f32,
            ]
        })
        .collect::<Vec<_>>();
    let pairs = page
        .edges
        .iter()
        .map(|e| {
            (
                names.binary_search(&e.relation.subject).unwrap(),
                names.binary_search(&e.relation.object).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let cost = |p: &[[f32; 2]]| {
        pairs
            .iter()
            .map(|&(i, j)| (p[i][0] - p[j][0]).powi(2) + (p[i][1] - p[j][1]).powi(2))
            .sum::<f32>()
    };
    for _ in 0..3 {
        for i in 0..n {
            for j in i + 1..n {
                let before = cost(&positions);
                positions.swap(i, j);
                if cost(&positions) >= before {
                    positions.swap(i, j);
                }
            }
        }
    }
    positions
}
fn boundary(from: [f32; 2], toward: [f32; 2]) -> [f32; 2] {
    let dx = toward[0] - from[0];
    let dy = toward[1] - from[1];
    let factor = (dx.abs() / (NODE_W / 2.0 + 2.0))
        .max(dy.abs() / (NODE_H / 2.0 + 2.0))
        .max(0.001)
        .recip();
    [from[0] + dx * factor, from[1] + dy * factor]
}
fn edge_color(edge: &GraphEdge) -> &'static str {
    if edge.explicit { SUCCESS } else { ACCENT_HOVER }
}
/// World-space geometry belongs to the paged graph projection, not the view or zoom state.
struct GraphGeometry {
    names: Vec<String>,
    positions: Vec<[f32; 2]>,
    routes: Vec<Vec<[f32; 2]>>,
}

impl GraphGeometry {
    fn same_topology(a: &GraphPage, b: &GraphPage) -> bool {
        a.edges.len() == b.edges.len()
            && a.edges.iter().zip(&b.edges).all(|(a, b)| {
                a.relation.subject == b.relation.subject && a.relation.object == b.relation.object
            })
    }

    fn new(page: &GraphPage) -> Self {
        let names = nodes(page);
        let positions = layout(page, &names);
        let mut pairs = BTreeMap::<(&str, &str), usize>::new();
        let routes = page
            .edges
            .iter()
            .map(|e| {
                let r = &e.relation;
                let a = positions[names.binary_search(&r.subject).unwrap()];
                let b = positions[names.binary_search(&r.object).unwrap()];
                let lane = pairs.entry((&r.subject, &r.object)).or_default();
                let bend = 9.0 + *lane as f32 * 6.0;
                *lane += 1;
                if r.subject == r.object {
                    let sign = if a[1] > HEIGHT / 2.0 { -1.0 } else { 1.0 };
                    vec![
                        [a[0] - 36.0, a[1] + sign * 18.0],
                        [a[0] - 43.0, a[1] + sign * (35.0 + bend)],
                        [a[0] + 43.0, a[1] + sign * (35.0 + bend)],
                        [a[0] + 36.0, a[1] + sign * 18.0],
                    ]
                } else {
                    let d = [b[0] - a[0], b[1] - a[1]];
                    let length = d[0].hypot(d[1]).max(1.0);
                    let mid = [
                        (a[0] + b[0]) / 2.0 - d[1] / length * bend,
                        (a[1] + b[1]) / 2.0 + d[0] / length * bend,
                    ];
                    vec![boundary(a, mid), mid, boundary(b, mid)]
                }
            })
            .collect();
        Self {
            names,
            positions,
            routes,
        }
    }
}

fn arrows(graph: &GraphBrowser) -> Shape {
    let mut shape = Shape::new();
    for (e, points) in graph.page.edges.iter().zip(&graph.geometry.routes) {
        let active = graph.edge.as_ref() == Some(&e.relation);
        let color = c(if active { TEXT } else { edge_color(e) });
        let z = graph.zoom;
        let scaled = points
            .iter()
            .map(|p| [p[0] * z, p[1] * z])
            .collect::<Vec<_>>();
        let end = scaled[scaled.len() - 1];
        let previous = scaled[scaled.len() - 2];
        let dx = end[0] - previous[0];
        let dy = end[1] - previous[1];
        let length = dx.hypot(dy).max(0.1);
        let u = [dx / length, dy / length];
        let base = [end[0] - u[0] * 9.0 * z, end[1] - u[1] * 9.0 * z];
        shape = shape
            .stroke(scaled, if active { 2.5 } else { 1.5 }, color)
            .fill(
                vec![
                    end,
                    [base[0] - u[1] * 4.5 * z, base[1] + u[0] * 4.5 * z],
                    [base[0] + u[1] * 4.5 * z, base[1] - u[0] * 4.5 * z],
                ],
                color,
            );
    }
    shape
}
fn graph_canvas(s: &State, graph: &GraphBrowser, scope: Scope, enabled: bool) -> El {
    let GraphGeometry {
        names, positions, ..
    } = &graph.geometry;
    let z = graph.zoom;
    let mut surface = el().size(WIDTH * z, HEIGHT * z).child(
        rune::canvas(arrows(graph))
            .absolute(0.0, 0.0)
            .size(WIDTH * z, HEIGHT * z)
            .a11y_hidden(),
    );
    for (i, name) in names.iter().cloned().enumerate() {
        let [x, y] = positions[i];
        let selected = graph.selected.as_ref() == Some(&name);
        let related = graph
            .selected_edge()
            .is_some_and(|e| e.relation.subject == name || e.relation.object == name);
        let visual = el()
            .key(node_key(&name))
            .absolute((x - NODE_W / 2.0) * z, (y - NODE_H / 2.0) * z)
            .size(NODE_W * z, NODE_H * z)
            .px(6.0)
            .radius(9.0)
            .border(
                1.0,
                c(if selected || related {
                    ACCENT_HOVER
                } else {
                    SETTINGS_BORDER
                }),
            )
            .fill(c(if selected {
                ACCENT_SOFT
            } else {
                SETTINGS_FIELD
            }))
            .hover_fill(c(ACCENT_SOFT))
            .center()
            .child(label(name.clone(), (11.0 * z).clamp(10.0, 14.0), 600.0, TEXT).truncate());
        surface = surface.child(
            rune_kit::headless::Button::new(visual)
                .label(&name)
                .disabled(!enabled)
                .on_press(move |s: &mut State| change(s, scope, |g, _| g.select_node(&name)))
                .build(),
        );
    }
    if graph.page.edges.is_empty() {
        surface = surface.child(
            col()
                .absolute(0.0, 0.0)
                .size(WIDTH * z, HEIGHT * z)
                .center()
                .child(sk::hint(s.t(i18n(
                    "rune.memory-graph.no-available-relations",
                    "Нет доступных связей",
                )))),
        );
    }
    col()
        .key("memory-graph-canvas")
        .grow(1.0)
        .min_w(0.0)
        .h(HEIGHT)
        .radius(9.0)
        .fill(c(BACKGROUND))
        .border(1.0, c(SETTINGS_BORDER))
        .scroll_xy()
        .child(surface)
}
fn evidence(s: &State, edge: &GraphEdge, snapshot: &CharacterMemorySnapshot) -> El {
    let r = &edge.relation;
    let mut details = col()
        .w_full()
        .gap(6.0)
        .child(label(format!("{} → {}", r.subject, r.object), 13.0, 650.0, TEXT).wrap_anywhere())
        .child(sk::ink(r.predicate.clone()).wrap_anywhere());
    if edge.explicit {
        details = details.child(label(
            s.t(i18n("rune.memory-graph.explicit-relation", "Явная связь")),
            11.0,
            600.0,
            SUCCESS,
        ));
    }
    if edge.source_count > 0 {
        details = details.child(label(
            format!(
                "{}: {}",
                s.t(i18n(
                    "rune.memory-graph.extracted-from-records",
                    "Извлечено из записей"
                )),
                edge.source_count
            ),
            11.0,
            600.0,
            ACCENT_HOVER,
        ));
        for source in &edge.sources {
            if let Some(record) = snapshot.records().iter().find(|r| r.id == source.id) {
                details = details.child(
                    col()
                        .w_full()
                        .padding(7.0)
                        .gap(3.0)
                        .radius(6.0)
                        .fill(c(SETTINGS_FIELD))
                        .child(
                            label(
                                format!("{} · rev {}", source.id.0, source.revision),
                                10.0,
                                400.0,
                                SUBTLE,
                            )
                            .wrap_anywhere()
                            .selectable(true),
                        )
                        .child(
                            label(record.content.clone(), 11.0, 400.0, TEXT)
                                .wrap_anywhere()
                                .selectable(true),
                        ),
                );
            }
        }
        if edge.source_count > edge.sources.len() {
            details = details.child(sk::hint(format!(
                "{} {} / {}",
                s.t(i18n("rune.memory-graph.shown", "Показано")),
                edge.sources.len(),
                edge.source_count
            )));
        }
    }
    details
}
pub(super) fn view(
    s: &State,
    graph: &GraphBrowser,
    snapshot: &CharacterMemorySnapshot,
    enabled: bool,
) -> El {
    let scope = graph.scope(s.navigation_epoch());
    let revision = graph.query.content_revision();
    let p = &graph.page;
    let mut list = col().w_full().gap(6.0);
    if let Some(edge) = graph.selected_edge() {
        list = list.child(evidence(s, edge, snapshot));
        list = list.child(
            sk::button_enabled(
                "memory-graph-edge-back",
                s.t(i18n(
                    "rune.memory-graph.back-to-relations",
                    "К списку связей",
                )),
                None,
                false,
                enabled,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| change(s, scope, |g, _| g.clear_edge()))
            .build(),
        );
    } else {
        if let Some(name) = graph.selected.clone() {
            list = list
                .child(label(name.clone(), 13.0, 650.0, TEXT).wrap_anywhere())
                .child(
                    sk::button_enabled(
                        "memory-graph-focus",
                        s.t(i18n("rune.memory-graph.all-neighbours", "Все соседи")),
                        None,
                        false,
                        enabled,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.graph_filter_at(scope, revision, FilterIntent::Neighbours(name.clone()))
                    })
                    .build(),
                );
        }
        for edge in &p.edges {
            let r = &edge.relation;
            if graph
                .selected
                .as_ref()
                .is_some_and(|n| n != &r.subject && n != &r.object)
            {
                continue;
            }
            let visual = col()
                .key(edge_key(r))
                .w_full()
                .padding(7.0)
                .gap(3.0)
                .radius(7.0)
                .fill(c(SETTINGS_FIELD))
                .hover_fill(c(ACCENT_SOFT))
                .child(
                    label(format!("{} → {}", r.subject, r.object), 11.0, 650.0, TEXT)
                        .wrap_anywhere(),
                )
                .child(
                    label(
                        format!(
                            "{} · {}{}",
                            r.predicate,
                            if edge.explicit {
                                s.t(i18n("rune.memory-graph.explicit", "явная"))
                            } else {
                                s.t(i18n("rune.memory-graph.extracted", "извлечена"))
                            },
                            if edge.source_count > 0 {
                                format!(" · {}", edge.source_count)
                            } else {
                                String::new()
                            }
                        ),
                        11.0,
                        400.0,
                        edge_color(edge),
                    )
                    .wrap_anywhere(),
                );
            let accessible = format!("{} {} {}", r.subject, r.predicate, r.object);
            let relation = r.clone();
            list = list.child(
                rune_kit::headless::Button::new(visual)
                    .label(accessible)
                    .disabled(!enabled)
                    .on_press(move |s: &mut State| s.select_graph_edge_at(scope, &relation))
                    .build(),
            );
        }
    }
    let search = s.t(i18n(
        "rune.memory-graph.entity-or-relation",
        "Сущность или связь",
    ));
    let prev = p.offset.saturating_sub(PAGE_EDGES);
    let next = p.next_offset;
    col()
        .key("memory-graph-view")
        .w_full()
        .gap(9.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    sk::button_enabled(
                        "memory-graph-back",
                        s.t(i18n("rune.memory-graph.memory-records", "Записи памяти")),
                        None,
                        false,
                        enabled,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.close_memory_graph_at(scope);
                    })
                    .build(),
                )
                .child(
                    label(
                        s.t(i18n("rune.memory-graph.relation-graph", "Граф связей")),
                        15.0,
                        700.0,
                        TEXT,
                    )
                    .grow(1.0),
                )
                .child(sk::hint(
                    s.t(i18n("rune.memory-graph.read-only", "Только чтение")),
                )),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).child(sk::line_edit_opt(
                    &graph.query,
                    "memory-graph-search",
                    &search,
                    search.clone(),
                    enabled,
                    move |s: &mut State| s.graph_query_at(scope),
                )))
                .child(
                    sk::button_enabled(
                        "memory-graph-submit",
                        s.t(i18n("rune.memory-graph.search", "Найти")),
                        None,
                        false,
                        enabled,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.graph_filter_at(scope, revision, FilterIntent::Search)
                    })
                    .build(),
                )
                .child(
                    sk::button_enabled(
                        "memory-graph-all",
                        s.t(i18n("rune.memory-graph.all-relations", "Все связи")),
                        None,
                        false,
                        enabled
                            && (graph.focus.is_some()
                                || graph.selected.is_some()
                                || !graph.applied.is_empty()
                                || !graph.query.text.is_empty()),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.graph_filter_at(scope, revision, FilterIntent::All)
                    })
                    .build(),
                ),
        )
        .child(sk::hint(format!(
            "{}: {} · {}: {} · {}: {}{}",
            s.t(i18n(
                "rune.memory-graph.linked-entities",
                "Сущностей в связях"
            )),
            p.total_nodes,
            s.t(i18n("rune.memory-graph.relations", "Связей")),
            p.total_edges,
            s.t(i18n("rune.memory-graph.matching", "Найдено")),
            p.matching_edges,
            graph
                .focus
                .as_ref()
                .map(|f| format!(
                    " · {}: {f}",
                    s.t(i18n("rune.memory-graph.neighbours", "Соседи"))
                ))
                .unwrap_or_default()
        )))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(label(
                    s.t(i18n("rune.memory-graph.explicit-legend", "● Явные")),
                    11.0,
                    500.0,
                    SUCCESS,
                ))
                .child(label(
                    s.t(i18n("rune.memory-graph.extracted-legend", "● Извлечённые")),
                    11.0,
                    500.0,
                    ACCENT_HOVER,
                ))
                .child(spacer())
                .child(
                    sk::button_enabled(
                        "memory-graph-zoom-out",
                        "−".into(),
                        None,
                        false,
                        enabled && graph.zoom > 0.75,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        change(s, scope, |g, _| g.zoom = (g.zoom - 0.25).max(0.75))
                    })
                    .build(),
                )
                .child(
                    sk::button_enabled(
                        "memory-graph-zoom-reset",
                        format!("{}%", (graph.zoom * 100.0) as u32),
                        None,
                        false,
                        enabled,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| change(s, scope, |g, _| g.zoom = 1.0))
                    .build(),
                )
                .child(
                    sk::button_enabled(
                        "memory-graph-zoom-in",
                        "+".into(),
                        None,
                        false,
                        enabled && graph.zoom < 2.0,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        change(s, scope, |g, _| g.zoom = (g.zoom + 0.25).min(2.0))
                    })
                    .build(),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .child(graph_canvas(s, graph, scope, enabled))
                .child(
                    col()
                        .key("memory-graph-details")
                        .w(245.0)
                        .shrink()
                        .h(HEIGHT)
                        .padding(7.0)
                        .radius(9.0)
                        .border(1.0, c(SETTINGS_BORDER))
                        .scroll(ScrollSpec::default())
                        .child(list),
                ),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    sk::button_enabled(
                        "memory-graph-prev",
                        "‹".into(),
                        None,
                        false,
                        enabled && p.offset > 0,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        change(s, scope, |g, snapshot| g.rebuild(snapshot, prev))
                    })
                    .build(),
                )
                .child(sk::hint(format!(
                    "{}–{} / {}",
                    if p.edges.is_empty() { 0 } else { p.offset + 1 },
                    p.offset + p.edges.len(),
                    p.matching_edges
                )))
                .child(
                    sk::button_enabled(
                        "memory-graph-next",
                        "›".into(),
                        None,
                        false,
                        enabled && next.is_some(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        change(s, scope, |g, snapshot| {
                            if let Some(next) = next {
                                g.rebuild(snapshot, next)
                            }
                        })
                    })
                    .build(),
                )
                .child(sk::hint(s.t(i18n(
                    "rune.memory-graph.memory-snapshot-refresh-on-demand",
                    "Снимок памяти · обновление по кнопке",
                )))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(edges: &[(&str, &str, &str)]) -> GraphPage {
        GraphPage {
            edges: edges
                .iter()
                .map(|&(a, p, b)| GraphEdge {
                    relation: MemoryRelation {
                        subject: a.into(),
                        predicate: p.into(),
                        object: b.into(),
                    },
                    explicit: true,
                    sources: vec![],
                    source_count: 0,
                })
                .collect(),
            total_edges: edges.len(),
            total_nodes: 0,
            matching_edges: edges.len(),
            offset: 0,
            next_offset: None,
        }
    }

    #[test]
    fn geometry_preserves_parallel_reverse_and_self_loop_routes() {
        let p = page(&[
            ("a", "first", "b"),
            ("a", "second", "b"),
            ("b", "reverse", "a"),
            ("a", "self", "a"),
        ]);
        let g = GraphGeometry::new(&p);
        assert_eq!(g.names, ["a", "b"]);
        assert_eq!(
            g.routes.iter().map(Vec::len).collect::<Vec<_>>(),
            [3, 3, 3, 4]
        );
        assert_ne!(g.routes[0][1], g.routes[1][1]);
        assert_ne!(g.routes[0][1], g.routes[2][1]);
        let distance = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
        assert!(
            distance(g.routes[0][0], g.positions[0]) < distance(g.routes[0][0], g.positions[1])
        );
        assert!(
            distance(g.routes[2][0], g.positions[1]) < distance(g.routes[2][0], g.positions[0])
        );
        assert!(g.routes.iter().flatten().flatten().all(|v| v.is_finite()));
        let mut changed_evidence = page(&[
            ("a", "renamed", "b"),
            ("a", "second", "b"),
            ("b", "reverse", "a"),
            ("a", "self", "a"),
        ]);
        changed_evidence.edges[0].explicit = false;
        assert!(GraphGeometry::same_topology(&p, &changed_evidence));
        changed_evidence.edges[0].relation.object = "c".into();
        assert!(!GraphGeometry::same_topology(&p, &changed_evidence));
    }

    #[test]
    fn geometry_preserves_full_parallel_lane_and_loop_capacity() {
        let predicates = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7"];
        let parallel = predicates
            .iter()
            .map(|p| ("a", *p, "b"))
            .collect::<Vec<_>>();
        let loops = predicates
            .iter()
            .map(|p| ("a", *p, "a"))
            .collect::<Vec<_>>();
        let mixed = [
            ("a", "r0", "b"),
            ("a", "r1", "b"),
            ("a", "r2", "b"),
            ("b", "r3", "a"),
            ("b", "r4", "a"),
            ("a", "r5", "a"),
            ("a", "r6", "a"),
            ("b", "r7", "b"),
        ];
        for edges in [&parallel[..], &loops[..], &mixed[..]] {
            let p = page(edges);
            let g = GraphGeometry::new(&p);
            assert_eq!(g.routes.len(), PAGE_EDGES);
            for (i, route) in g.routes.iter().enumerate() {
                assert!(route.iter().flatten().all(|v| v.is_finite()));
                assert_ne!(
                    route[route.len() - 1],
                    route[route.len() - 2],
                    "degenerate terminal tangent at {i}"
                );
                for other in &g.routes[..i] {
                    assert_ne!(route, other, "coincident directed routes");
                }
                for z in [0.75, 1.0, 1.25, 1.5, 1.75, 2.0] {
                    let end = route[route.len() - 1].map(|v| v * z);
                    let previous = route[route.len() - 2].map(|v| v * z);
                    assert!((end[0] - previous[0]).hypot(end[1] - previous[1]) > 0.1);
                }
            }
            let mut observed = page(edges);
            for edge in &mut observed.edges {
                edge.explicit = false;
                edge.source_count = 3;
            }
            assert!(GraphGeometry::same_topology(&p, &observed));
            assert_eq!(g.routes, GraphGeometry::new(&observed).routes);
        }
    }

    #[test]
    fn graph_keys_preserve_directed_identity_without_path_delimiter_collisions() {
        let p = page(&[
            ("a/b", "c", "d"),
            ("a", "b/c", "d"),
            ("d", "c", "a/b"),
            ("a/b", "different", "d"),
            ("Мита", "c", "d"),
        ]);
        let keys = p
            .edges
            .iter()
            .map(|e| edge_key(&e.relation))
            .collect::<BTreeSet<_>>();
        assert_eq!(keys.len(), p.edges.len());
        assert!(keys.iter().all(|k| !k.contains('/')));
        assert_ne!(node_key("a/b"), node_key("a%2fb"));
        let mut changed = p.edges[0].clone();
        changed.explicit = false;
        assert_eq!(edge_key(&changed.relation), edge_key(&p.edges[0].relation));
    }

    #[test]
    fn geometry_handles_empty_and_maximal_page_without_view() {
        assert!(GraphGeometry::new(&page(&[])).positions.is_empty());
        let p = page(&[
            ("a", "r", "b"),
            ("c", "r", "d"),
            ("e", "r", "f"),
            ("g", "r", "h"),
            ("i", "r", "j"),
            ("k", "r", "l"),
            ("m", "r", "n"),
            ("o", "r", "p"),
        ]);
        let g = GraphGeometry::new(&p);
        assert_eq!(g.positions.len(), 16);
        assert_eq!(g.routes.len(), PAGE_EDGES);
        assert_eq!(g.positions, GraphGeometry::new(&p).positions);
        assert!(g.positions.iter().flatten().all(|v| v.is_finite()));
    }
}
