//! The manual guide is a nonmodal window; onboarding and durable settings stay in State/Core.
use super::{
    features::guide::GuideBinding,
    pages::onboarding::{GuideAction, GuideSnapshot, guide_logo, guide_view},
    state::State,
    theme::{BACKGROUND, c},
};
use rune::{App, AppHandle, AppSpec, Cx, El, Image, WindowOptions, WindowSpec, el};
use std::sync::Arc;

pub(super) struct GuideWindow {
    snapshot: Option<GuideSnapshot>,
    logo: Option<Image>,
    sink: Option<Arc<dyn Fn(GuideBinding, GuideAction) + Send + Sync>>,
}

impl GuideWindow {
    fn empty() -> Self {
        Self {
            snapshot: None,
            logo: None,
            sink: None,
        }
    }
    #[cfg(test)]
    pub(super) fn fixture(
        s: &State,
        sink: impl Fn(GuideBinding, GuideAction) + Send + Sync + 'static,
    ) -> Self {
        Self {
            snapshot: Some(GuideSnapshot::from_state(s, true)),
            logo: Some(s.assets.logo.clone()),
            sink: Some(Arc::new(sink)),
        }
    }
    fn send(&mut self, binding: Option<GuideBinding>, action: GuideAction) {
        let Some(binding) = binding else {
            return;
        };
        if self.snapshot.as_ref().and_then(|snapshot| snapshot.binding) != Some(binding) {
            return;
        }
        if let Some(sink) = &self.sink {
            sink(binding, action);
        }
    }
    pub(super) fn register(
        app: &mut App<State>,
        main: AppHandle<State>,
        fonts: &'static [&'static [u8]],
    ) -> AppHandle<Self> {
        let mut spec = AppSpec::new("NeuroMita · Guide", (1180.0, 820.0), Self::empty, view);
        spec.fonts = fonts;
        spec.min_size = Some((820.0, 560.0));
        spec.families = (
            "Segoe UI Variable, Segoe UI, Arial, Arimo, Liberation Sans, Inter",
            "ui-monospace",
        );
        let (handle, _) = app.window(
            WindowSpec::new("guide-window", spec)
                .options(WindowOptions::default().visible(false))
                .on_close(|window, _| {
                    let binding = window
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.binding);
                    window.send(binding, GuideAction::WindowClosed);
                }),
        );
        handle.update(move |window, _| {
            window.sink = Some(Arc::new(move |binding, action| {
                main.update_if(move |s, _| s.guide_window_action(binding, action));
            }));
        });
        handle
    }
    pub(super) fn project(&mut self, snapshot: GuideSnapshot, logo: Image) -> bool {
        let Some(binding) = snapshot.binding else {
            return false;
        };
        if binding.manual_generation().is_none()
            || self
                .snapshot
                .as_ref()
                .and_then(|current| current.binding)
                .is_some_and(|current| current.revision() > binding.revision())
        {
            return false;
        }
        let changed = self.snapshot.as_ref() != Some(&snapshot);
        self.snapshot = Some(snapshot);
        self.logo = Some(logo);
        changed
    }
}

pub(super) fn view(window: &GuideWindow, _: &mut Cx<GuideWindow>) -> El {
    match &window.snapshot {
        Some(snapshot) => guide_view(
            snapshot,
            guide_logo(window.logo.as_ref()),
            GuideWindow::send,
        ),
        None => el().w_full().h_full().fill(c(BACKGROUND)),
    }
}
