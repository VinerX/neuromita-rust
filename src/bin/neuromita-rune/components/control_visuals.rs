//! Shared UI controls with no application-state or surface dependency.
use crate::desktop::theme::*;
use rune::{El, Family, TextStyle, el, text};

pub fn glyph(code: char, size: f32, color: &str) -> El {
    text(code.to_string())
        .font(TextStyle::new(size, 900.0).family(Family::Named("Font Awesome 6 Free Solid")))
        .color(c(color))
        .a11y_hidden()
}
pub fn static_glyph(code: char, size: f32, color: &str) -> El {
    glyph(code, size, color)
        .key(format!("glyph-{code}-{color}"))
        .instant_changes()
        .transition(rune::Transition::none())
}
pub(in crate::desktop) fn icon_button(
    key: &str,
    title: String,
    icon: char,
    size: f32,
    enabled: bool,
    selected: bool,
) -> rune_kit::headless::Button {
    let visual = el()
        .key(key)
        .help(&title)
        .size(size, size)
        .center()
        .radius(10.0)
        .fill(c(if selected { ACCENT_SOFT } else { TRANSPARENT }))
        .hover_fill(c(SETTINGS_BUTTON_HOVER))
        .focus_ring(2.0, 1.0, c(ACCENT))
        .child(static_glyph(
            icon,
            if size >= 40.0 { 18.0 } else { 14.0 },
            if enabled { ICON } else { SUBTLE },
        ));
    rune_kit::headless::Button::new(visual)
        .label(title)
        .disabled(!enabled)
}
