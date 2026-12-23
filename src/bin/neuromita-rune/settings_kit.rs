//! Shared settings controls; consistent geometry and semantic colors.
use super::{settings_state::Edit, state::State, theme::*};
use rune::{El, TextStyle, col, el, row, text};

pub use super::components::control_visuals::{glyph, static_glyph};
pub fn ink(value: impl Into<String>) -> El {
    label(value, 12.0, 400.0, TEXT)
}
pub fn hint(value: impl Into<String>) -> El {
    label(value, 11.0, 400.0, MUTED).wrap()
}
/// A single reserved status line. Busy, success and error text use the same geometry;
/// wrapping details remain available through native help and the live announcement.
pub fn operation_feedback(key: &str, message: Option<(String, &'static str)>) -> El {
    feedback(key, message, rune::Align::Start)
}
pub enum HeaderFeedback {
    Message(String, &'static str),
    Saving(String),
}
pub fn trailing_operation_feedback(key: &str, status: Option<HeaderFeedback>) -> El {
    match status {
        Some(HeaderFeedback::Saving(text)) => feedback_slot(key).justify_end().child(
            rune_kit::Loader::new()
                .size(16.0)
                .color(c(MUTED))
                .build(&kit())
                .key("settings-save-spinner")
                .label(&text)
                .help(text)
                .transition(rune::Transition::none()),
        ),
        Some(HeaderFeedback::Message(text, color)) => {
            feedback(key, Some((text, color)), rune::Align::End)
        }
        None => feedback_slot(key),
    }
}
fn feedback_slot(key: &str) -> El {
    row()
        .key(key)
        .w_full()
        .min_w(0.0)
        .h(20.0)
        .items_center()
        .role("status")
        .live_region(rune::LiveRegion::Polite)
}
fn feedback(key: &str, message: Option<(String, &'static str)>, align: rune::Align) -> El {
    feedback_slot(key).children(message.map(|(message, color)| {
        label(message.clone(), 12.0, 500.0, color)
            .align(align)
            .grow(1.0)
            .min_w(0.0)
            .truncate()
            .help_when_truncated(message)
    }))
}
pub fn heading(title: String, description: String, icon: char, large: bool) -> El {
    let (size, font, glyph_size, height) = if large {
        (48.0, 23.0, 27.0, 48.0)
    } else {
        (
            45.0,
            17.0,
            24.0,
            if description.is_empty() { 44.0 } else { 48.0 },
        )
    };
    row()
        .w_full()
        .min_h(height)
        .items_center()
        .gap(if large { 14.0 } else { 13.0 })
        .child(
            el().size(size, size)
                .radius(12.0)
                .fill(c(SETTINGS_HEADING_BG))
                .center()
                .child(static_glyph(icon, glyph_size, ACCENT)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(label(title, font, 700.0, TEXT).wrap())
                .child(label(description, if large { 12.0 } else { 11.0 }, 400.0, MUTED).wrap()),
        )
}
pub fn card(key: &str, padding: f32, gap: f32) -> El {
    col()
        .key(key)
        .w_full()
        .radius(14.0)
        .border(1.0, c(SETTINGS_BORDER))
        .fill(c(SETTINGS_PANEL))
        .padding(padding)
        .gap(gap)
}
pub fn button(
    key: &str,
    title: String,
    icon: Option<char>,
    accent: bool,
    decorate: impl FnOnce(El) -> El,
) -> rune_kit::headless::Button {
    button_enabled(key, title, icon, accent, true, decorate)
}
pub fn button_enabled(
    key: &str,
    title: String,
    icon: Option<char>,
    accent: bool,
    enabled: bool,
    decorate: impl FnOnce(El) -> El,
) -> rune_kit::headless::Button {
    rune_kit::headless::Button::new(decorate(button_visual(key, title, icon, accent, enabled)))
        .disabled(!enabled)
}
pub fn button_visual(
    key: &str,
    title: String,
    icon: Option<char>,
    accent: bool,
    enabled: bool,
) -> El {
    let ink = if enabled { TEXT } else { MUTED };
    let mut b = row()
        .key(key)
        .label(&title)
        .focus_ring(2.0, 1.0, c(ACCENT))
        .h(38.0)
        .px(if title.is_empty() { 0.0 } else { 12.0 })
        .gap(if title.is_empty() { 0.0 } else { 7.0 })
        .center()
        .radius(9.0)
        .fill(c(if accent { ACCENT } else { SETTINGS_BUTTON }))
        .border(
            1.0,
            c(if accent {
                ACCENT
            } else {
                SETTINGS_BUTTON_BORDER
            }),
        )
        .hover_fill(c(if accent {
            ACCENT_HOVER
        } else {
            SETTINGS_BUTTON_HOVER
        }));
    if let Some(icon) = icon {
        b = b.child(glyph(icon, 13.0, ink).key(format!("{key}-glyph")));
    }
    if title.is_empty() {
        b
    } else {
        b.child(label(title, 12.0, 650.0, ink).truncate())
    }
}
pub fn switch(s: &State, key: &str, title: String, on: bool, edit: Edit, enabled: bool) -> El {
    switch_control(
        key,
        title,
        on,
        enabled && !s.settings_locked(),
        move |s: &mut State| s.edit_settings(edit.clone()),
    )
}
pub fn switch_control(
    key: &str,
    title: String,
    on: bool,
    enabled: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    switch_for(key, title, on, enabled, action)
}
pub fn switch_for<S: 'static>(
    key: &str,
    title: String,
    on: bool,
    enabled: bool,
    action: impl Fn(&mut S) + 'static,
) -> El {
    let visual = el()
        .key(key)
        .focus_ring(2.0, 1.0, c(ACCENT))
        .size(42.0, 22.0)
        .radius(11.0)
        .child(
            el().key("track")
                .size(40.0, 20.0)
                .absolute(1.0, 1.0)
                .radius(10.0)
                .fill(c(if !enabled {
                    SETTINGS_SWITCH_DISABLED
                } else if on {
                    SETTINGS_SWITCH_ON
                } else {
                    SETTINGS_SWITCH_OFF
                })),
        )
        .child(
            el().key("knob")
                .size(16.0, 16.0)
                .absolute(if on { 23.0 } else { 3.0 }, 3.0)
                .radius(8.0)
                .fill(c(if enabled {
                    SETTINGS_SWITCH_KNOB
                } else {
                    SETTINGS_SWITCH_DISABLED_KNOB
                }))
                .border(1.0, c(SETTINGS_SWITCH_KNOB_BORDER))
                .motion(rune::Spring::new(0.14, 0.0)),
        );
    rune_kit::headless::Switch::new(on, visual)
        .label(title)
        .disabled(!enabled)
        .on_toggle(action)
        .build()
}
pub fn toggle_row(
    s: &State,
    key: &str,
    title: String,
    description: Option<String>,
    on: bool,
    edit: Edit,
    enabled: bool,
) -> El {
    let mut copy = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(ink(title.clone()).wrap());
    if let Some(description) = description {
        copy = copy.child(hint(description));
    }
    row()
        .w_full()
        .min_h(26.0)
        .items_center()
        .gap(10.0)
        .child(copy)
        .child(switch(s, key, title, on, edit, enabled))
}
pub fn status_pill(key: &str, message: String, color: &str) -> El {
    row()
        .key(key)
        .w_full()
        .h(36.0)
        .radius(9.0)
        .border(1.0, c(SETTINGS_BORDER))
        .fill(c(SETTINGS_FIELD))
        .px(12.0)
        .items_center()
        .gap(8.0)
        .child(el().size(8.0, 8.0).radius(4.0).fill(c(color)))
        .child(label(message, 11.0, 400.0, color).truncate().grow(1.0))
}
pub fn field_trigger(s: &State, key: &str, value: String, badge: Option<String>) -> El {
    field_trigger_with(
        key,
        value,
        badge,
        s.assets.icon("down", 11.0, ACCENT),
        false,
    )
}

pub fn field_trigger_with_overflow_help(s: &State, key: &str, value: String) -> El {
    field_trigger_with(key, value, None, s.assets.icon("down", 11.0, ACCENT), true)
}

pub fn loading_field_trigger(s: &State, key: &str) -> El {
    busy_field_trigger(key, s.t(super::strings::settings_choices_loading()), None)
}

pub fn busy_field_trigger(key: &str, value: String, badge: Option<String>) -> El {
    field_trigger_with(
        key,
        value,
        badge,
        rune_kit::Loader::new()
            .size(14.0)
            .color(c(ACCENT))
            .build(&kit())
            .key(format!("{key}-loader")),
        false,
    )
}

pub fn worker_choices_loading(s: &State) -> bool {
    !s.preview
        && s.model_catalog().catalog_observation().awaiting()
        && matches!(
            s.connection,
            super::state::Connection::Connecting | super::state::Connection::Connected(_)
        )
}

pub fn voice_choices_loading(s: &State) -> bool {
    !s.preview
        && s.model_catalog().voice_inventory().is_none()
        && matches!(
            s.connection,
            super::state::Connection::Connecting | super::state::Connection::Connected(_)
        )
}

fn field_trigger_with(
    key: &str,
    value: String,
    badge: Option<String>,
    end: El,
    overflow_help: bool,
) -> El {
    let text = if overflow_help {
        ink(value.clone())
            .key("text")
            .truncate()
            .help_when_truncated(value)
    } else {
        ink(value).truncate()
    };
    let mut r = row()
        .key(key)
        .w_full()
        .h(38.0)
        .radius(10.0)
        .fill(c(SETTINGS_FIELD))
        .border(1.0, c(SETTINGS_FIELD_BORDER))
        .px(10.0)
        .items_center()
        .gap(8.0)
        .child(text);
    if let Some(b) = badge {
        r = r.child(
            el().radius(5.0)
                .border(1.0, c(SETTINGS_FIELD_BORDER))
                .fill(c(SETTINGS_BUTTON))
                .px(6.0)
                .py(4.0)
                .child(label(b, 10.0, 400.0, TEXT)),
        );
    }
    r.child(spacer()).child(end)
}
pub fn collapsible(
    s: &State,
    key: &'static str,
    title: String,
    subtitle: Option<String>,
    icon: char,
    default_open: bool,
    content: El,
) -> El {
    collapsible_trailing(s, key, title, subtitle, icon, default_open, None, content)
}
pub fn collapsible_trailing(
    s: &State,
    key: &'static str,
    title: String,
    subtitle: Option<String>,
    icon: char,
    default_open: bool,
    trailing: Option<El>,
    content: El,
) -> El {
    let read = s.settings_section_read(key, default_open);
    let open = read.open;
    let binding = read.binding;
    let h = if subtitle.is_some() { 60.0 } else { 48.0 };
    let mut copy =
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(title.clone(), 12.0, 800.0, TEXT));
    if let Some(subtitle) = subtitle {
        copy = copy.child(hint(subtitle));
    }
    let visual = row()
        .key(format!("settings-section-{key}"))
        .focus_ring(2.0, 1.0, c(ACCENT))
        .min_h(h)
        .px(16.0)
        .gap(10.0)
        .items_center()
        .hover_fill(c(SETTINGS_HEADER_HOVER))
        .child(
            el().size(26.0, 26.0)
                .radius(9.0)
                .fill(c(SETTINGS_ICON_BG))
                .border(1.0, c(SETTINGS_ICON_BORDER))
                .center()
                .child(glyph(icon, 14.0, ICON)),
        )
        .child(copy)
        .children(trailing)
        .child(glyph(
            if open { '\u{f078}' } else { '\u{f054}' },
            13.0,
            SETTINGS_ARROW,
        ));
    let header = rune_kit::headless::Button::new(visual)
        .label(title)
        .expanded(open)
        .on_press(move |s: &mut State| {
            if let Some(binding) = binding {
                s.settings_section_intent(binding);
            }
        })
        .build();
    let root = col()
        .key(format!("settings-group-{key}"))
        .w_full()
        .radius(14.0)
        .border(1.0, c(SETTINGS_BORDER))
        .fill(c(SETTINGS_SECTION))
        .clip_rounded(14.0)
        .child(header);
    if open {
        root.child(
            col()
                .w_full()
                .fill(c(SETTINGS_SECTION_CONTENT))
                .px(20.0)
                .pt(8.0)
                .pb(16.0)
                .child(content),
        )
    } else {
        root
    }
}
pub fn value_row(title: String, value: String) -> El {
    row()
        .min_h(26.0)
        .gap(10.0)
        .items_center()
        .child(ink(title).grow(1.0).wrap())
        .child(ink(value).wrap())
}

pub fn field_row(title: String, control: El) -> El {
    row()
        .w_full()
        .h(42.0)
        .items_center()
        .gap(8.0)
        .child(ink(title).w(145.0).wrap())
        .child(col().grow(1.0).min_w(0.0).child(control))
}
pub fn form_kit() -> rune_kit::Kit {
    let mut k = kit();
    k.c.bg_base = c(SETTINGS_FIELD);
    k.c.surface_base = c(SETTINGS_FIELD);
    k.c.border_base = c(SETTINGS_FIELD_BORDER);
    k.c.text_faint = c(MUTED);
    k.radius.md = 10.0;
    k
}

/// Native non-searchable select semantics, with the application's existing field chrome.
pub fn form_select(
    key: &str,
    trigger: El,
    title: String,
    current: Option<&str>,
    options: impl IntoIterator<Item = rune_kit::headless::SelectOption>,
    enabled: bool,
    width: f32,
) -> rune_kit::headless::Select {
    let kit = form_kit();
    let metrics = rune_kit::PopupRowMetrics::kit(&kit);
    let hover = kit.c.hover;
    let check = kit.glyph.check_small;
    let icon_color = kit.c.icon_base;
    let font = kit.ty.ui_compact;
    let ink = kit.c.text_base;
    let surface = kit.elevate(
        col()
            .min_w(width)
            .max_w(600.0)
            .min_h(0.0)
            .radius(kit.radius.md)
            .fill(kit.c.layer_01)
            .border(1.0, kit.c.border_base),
        &kit.elevation.floating,
    );
    rune_kit::headless::Select::new(key)
        .options(options)
        .current(current)
        .label(title)
        .trigger(trigger)
        .disabled(!enabled)
        .gap(6.0)
        .surface(surface)
        .rows_container(col().key("rows").padding(4.0).items_stretch())
        .wrap_rows(move |rows| {
            kit.scroll_bar(
                col()
                    .key("select-scroll")
                    .max_h(320.0)
                    .min_h(0.0)
                    .shrink()
                    .scroll(rune::ScrollSpec::default())
                    .child(rows),
            )
        })
        .render_option(move |opt| {
            let item = row()
                .h(metrics.height)
                .pl(12.0)
                .pr(6.0)
                .gap(8.0)
                .radius(metrics.radius)
                .center_y()
                .child(
                    text(opt.label)
                        .font(font)
                        .color(ink)
                        .shrink()
                        .truncate()
                        .a11y_hidden(),
                )
                .child(rune::spacer().a11y_hidden())
                .child(
                    el().key("indicator")
                        .size(16.0, 16.0)
                        .center()
                        .a11y_hidden()
                        .child(
                            rune::icon(check, 14.0)
                                .color(icon_color)
                                .opacity(if opt.selected { 1.0 } else { 0.0 }),
                        ),
                );
            if opt.disabled {
                item.layer_opacity(0.5)
            } else {
                item.focus_highlight(hover)
            }
        })
}

/// QLineEdit geometry used in editor forms. Keep the actual input on the centered text line.
pub fn line_edit<S: 'static>(
    edit: &rune::TextEdit,
    key: &str,
    title: &str,
    placeholder: String,
    enabled: bool,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut rune::TextEdit + 'static,
) -> El {
    line_edit_changed(edit, key, title, placeholder, enabled, access, None)
}
fn line_edit_control(
    edit: &rune::TextEdit,
    title: &str,
    placeholder: String,
    enabled: bool,
) -> (rune_kit::Kit, rune_kit::TextInput) {
    let mut kit = form_kit();
    kit.metrics.field = Some(rune_kit::FieldMetrics {
        padding_x: 12.0,
        radius: 7.0,
        ..rune_kit::FieldMetrics::kit(&kit)
    });
    let field = rune_kit::TextInput::new(edit)
        .label(title)
        .placeholder(placeholder)
        .width(None)
        .height(40.0)
        .text_style(TextStyle::new(12.0, 400.0).lh(18.0))
        .disabled(!enabled);
    (kit, field)
}
pub fn line_edit_changed<S: 'static>(
    edit: &rune::TextEdit,
    key: &str,
    title: &str,
    placeholder: String,
    enabled: bool,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut rune::TextEdit + 'static,
    change: Option<fn(&mut S, &mut rune::Tx)>,
) -> El {
    let (kit, field) = line_edit_control(edit, title, placeholder, enabled);
    let mut field = field.on_edit(access);
    if let Some(change) = change {
        field = field.on_change(change);
    }
    field.build(&kit).key(key)
}
pub fn line_edit_opt<S: 'static>(
    edit: &rune::TextEdit,
    key: &str,
    title: &str,
    placeholder: String,
    enabled: bool,
    access: impl for<'a> Fn(&'a mut S) -> Option<&'a mut rune::TextEdit> + 'static,
) -> El {
    let (kit, field) = line_edit_control(edit, title, placeholder, enabled);
    field.on_edit_opt(access).build(&kit).key(key)
}

pub fn line_edit_opt_changed<S: 'static>(
    edit: &rune::TextEdit,
    key: &str,
    title: &str,
    placeholder: String,
    enabled: bool,
    access: impl for<'a> Fn(&'a mut S) -> Option<&'a mut rune::TextEdit> + 'static,
    change: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let (kit, field) = line_edit_control(edit, title, placeholder, enabled);
    field
        .on_edit_opt(access)
        .on_change(change)
        .build(&kit)
        .key(key)
}

#[derive(Clone, Copy)]
pub enum SecretFieldGeometry {
    Api,
    Voice,
}

/// Native non-clone secret binding, preserving the existing form chrome and input key path.
pub fn secret_line<S: 'static>(
    secret: &rune::SecretInput,
    key: &str,
    title: &str,
    placeholder: String,
    enabled: bool,
    geometry: SecretFieldGeometry,
    access: impl for<'a> Fn(&'a mut S) -> Option<&'a mut rune::SecretInput> + 'static,
) -> El {
    let kit = form_kit();
    let mut metrics = rune_kit::FieldMetrics::kit(&kit);
    let (height, style) = if matches!(geometry, SecretFieldGeometry::Api) {
        metrics.padding_x = 12.0;
        metrics.radius = 7.0;
        (40.0, TextStyle::new(12.0, 400.0).lh(18.0))
    } else {
        (38.0, TextStyle::new(12.0, 400.0))
    };
    let ink = kit.c.text_base;
    let mut raw = rune::secret_input(secret, style)
        .key("input")
        .color(ink)
        .placeholder(placeholder.clone(), kit.field_placeholder_color())
        .caret(ink, kit.selection())
        .grow(1.0)
        .shrink()
        .min_w(0.0);
    if enabled {
        raw = raw.on_secret_edit_opt(access);
    }
    let field = rune_kit::headless::TextField::wrap(raw)
        .single_line()
        .label(title)
        .placeholder_text(placeholder)
        .disabled(!enabled)
        .build();
    let value = row()
        .key("value")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(6.0)
        .center_y()
        .clip_rounded(0.0)
        .child(el().w((metrics.padding_x - 6.0).max(0.0)))
        .child(field);
    let focused = enabled && secret.is_focused();
    let shell = rune_kit::headless::TextField::textbox_container(row())
        .key(key)
        .w_full()
        .h(height)
        .pr(metrics.padding_x)
        .gap(8.0)
        .child(value)
        .radius(metrics.radius)
        .token_motion(kit.motion.control);
    let shell = kit.hover_surface(
        shell,
        kit.c.bg_base,
        kit.c.hover,
        false,
        enabled && !focused,
    );
    let shell = if focused {
        shell.outline(
            metrics.focus_width,
            metrics.focus_offset,
            kit.c.border_focus,
        )
    } else {
        kit.elevate(shell, kit.elevation.input())
    };
    kit.disabled_dim(shell, !enabled)
}

pub fn read_only_field(key: &str, title: &str, value: String, arrow: bool) -> El {
    row()
        .key(key)
        .role(if arrow { "combobox" } else { "textbox" })
        .label(title)
        .disabled(true)
        .w_full()
        .min_w(0.0)
        .h(40.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .radius(7.0)
        .fill(c(SETTINGS_FIELD))
        .border(1.0, c(SETTINGS_BORDER))
        .child(
            label(value, 12.0, 400.0, MUTED)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(arrow.then(|| glyph('\u{f078}', 12.0, MUTED)))
}

/// QSpinBox-style shared control. The caller owns validation, stepping and durable writes.
pub fn spinbox<S: 'static>(
    edit: &rune::TextEdit,
    key: &str,
    title: &str,
    enabled: bool,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut rune::TextEdit + 'static,
    commit: impl Fn(&mut S, i32) + Clone + 'static,
) -> El {
    spinbox_scoped(edit, key, title, enabled, move |s| Some(access(s)), commit)
}

/// The fallible edit lens also fences delayed input after its surface has retired.
pub fn spinbox_scoped<S: 'static>(
    edit: &rune::TextEdit,
    key: &str,
    title: &str,
    enabled: bool,
    access: impl for<'a> Fn(&'a mut S) -> Option<&'a mut rune::TextEdit> + 'static,
    commit: impl Fn(&mut S, i32) + Clone + 'static,
) -> El {
    let mut kit = form_kit();
    kit.c.bg_base = c(TRANSPARENT);
    kit.c.surface_base = c(TRANSPARENT);
    kit.c.border_base = c(TRANSPARENT);
    let input = rune_kit::TextInput::new(edit)
        .label(title)
        .width(None)
        .height(34.0)
        .text_style(TextStyle::new(12.0, 400.0).lh(18.0))
        .disabled(!enabled);
    let input = if enabled {
        let submit = commit.clone();
        let key_commit = commit.clone();
        input
            .on_edit_opt(access)
            .on_submit(move |s: &mut S, _| submit(s, 0))
            .on_key(move |s: &mut S, e, _| match e.key {
                rune::Key::Up => {
                    key_commit(s, 1);
                    true
                }
                rune::Key::Down => {
                    key_commit(s, -1);
                    true
                }
                _ => false,
            })
    } else {
        input
    };
    let input = input.build(&kit).key(format!("{key}-value"));
    let surface = c(SETTINGS_SPIN_ARROWS);
    row()
        .w(110.0)
        .h(36.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(c(SETTINGS_FIELD))
        .border(1.0, c(SETTINGS_BORDER))
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .h(34.0)
                .radius(7.0)
                .fill(surface)
                .child(input),
        )
        .child(
            col().w(18.0).gap(0.0).fill(surface).children(
                [(1, "up", '\u{f077}'), (-1, "down", '\u{f078}')]
                    .into_iter()
                    .map(|(step, dir, icon)| {
                        let visual = el()
                            .key(format!("{key}-{dir}"))
                            .size(18.0, 17.0)
                            .center()
                            .child(glyph(icon, 8.0, MUTED).layer_opacity(if enabled {
                                1.0
                            } else {
                                0.5
                            }));
                        let visual = if enabled {
                            visual.hover_fill(c(SETTINGS_BUTTON_HOVER))
                        } else {
                            visual
                        };
                        let commit = commit.clone();
                        rune_kit::headless::Button::new(visual)
                            .label(if step > 0 { "+" } else { "\u{2212}" })
                            .disabled(!enabled)
                            .press_on_return(false)
                            .on_press(move |s: &mut S| commit(s, step))
                            .build()
                    }),
            ),
        )
}

/// Original ASR-style setting row: icon, two-line copy, trailing control.
pub fn icon_setting_row(
    key: &str,
    title: String,
    hint_text: String,
    icon: char,
    control: El,
) -> El {
    row()
        .key(key)
        .w_full()
        .min_h(52.0)
        .radius(10.0)
        .border(1.0, c(SETTINGS_ASR_ROW_BORDER))
        .fill(c(SETTINGS_ASR_ROW))
        .px(10.0)
        .py(8.0)
        .gap(10.0)
        .items_center()
        .child(
            el().size(36.0, 36.0)
                .radius(10.0)
                .fill(c(SETTINGS_HEADING_BG))
                .center()
                .child(glyph(icon, 17.0, ACCENT)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(label(title, 13.0, 600.0, TEXT).wrap())
                .child(label(hint_text, 12.0, 400.0, MUTED).wrap()),
        )
        .child(control)
}
pub fn checkbox(
    s: &State,
    key: &str,
    title: String,
    checked: bool,
    edit: Edit,
    enabled: bool,
) -> El {
    checkbox_for(
        key,
        title,
        checked,
        enabled && !s.settings_locked(),
        move |s: &mut State| s.edit_settings(edit.clone()),
    )
}

pub fn checkbox_for<S: 'static>(
    key: &str,
    title: String,
    checked: bool,
    enabled: bool,
    action: impl Fn(&mut S) + 'static,
) -> El {
    let visual = checkbox_visual(key, checked);
    rune_kit::headless::Checkbox::new(checked, visual)
        .label(title)
        .disabled(!enabled)
        .on_toggle(action)
        .build()
}

fn checkbox_visual(key: &str, checked: bool) -> El {
    el().key(key)
        .focus_ring(2.0, 1.0, c(ACCENT))
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .border(1.0, c(if checked { ACCENT_HOVER } else { MUTED }))
        .fill(c(if checked { ACCENT } else { SETTINGS_FIELD }))
        .children(checked.then(|| glyph('\u{f00c}', 11.0, TEXT)))
}

pub fn labeled_checkbox_for<S: 'static>(
    key: &str,
    title: String,
    checked: bool,
    enabled: bool,
    action: impl Fn(&mut S) + 'static,
) -> El {
    let visual = row()
        .key(key)
        .w_full()
        .items_center()
        .gap(10.0)
        .child(checkbox_visual(&format!("{key}-mark"), checked))
        .child(
            label(title.clone(), 13.0, 500.0, TEXT)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        );
    rune_kit::headless::Checkbox::new(checked, visual)
        .label(title)
        .disabled(!enabled)
        .on_toggle(action)
        .build()
}
