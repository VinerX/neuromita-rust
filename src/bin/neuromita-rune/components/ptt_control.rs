//! Native hold input adapter. The caller owns session admission and mandatory release.
use super::super::ptt_hold::Source;
use rune::{El, Phase, PhysicalInput, PhysicalKeyCode};

pub(in crate::desktop) fn bind<S: 'static, B: Copy + 'static>(
    visual: El,
    enabled: bool,
    binding: B,
    press: fn(&mut S, B, Source),
    release: fn(&mut S, B, Option<Source>),
) -> El {
    rune_kit::headless::Button::new(
        visual
            .on_physical_input(move |s: &mut S, event, _| match event {
                PhysicalInput::Key {
                    key: PhysicalKeyCode::Space,
                    pressed,
                    repeat,
                    ..
                } => {
                    if !*repeat {
                        if *pressed {
                            press(s, binding, Source::Keyboard);
                        } else {
                            release(s, binding, Some(Source::Keyboard));
                        }
                    }
                    true
                }
                PhysicalInput::FocusLost => {
                    release(s, binding, None);
                    false
                }
                _ => false,
            })
            .on_focus_change(move |s: &mut S, focused, _| {
                if !focused {
                    release(s, binding, None);
                }
            })
            .drag_threshold(0.0)
            .on_drag(move |s: &mut S, d, _| match d.phase {
                Phase::Down => press(s, binding, Source::Pointer),
                Phase::Up => release(s, binding, Some(Source::Pointer)),
                _ => {}
            }),
    )
    .disabled(!enabled)
    .press_on_return(false)
    .build()
}
