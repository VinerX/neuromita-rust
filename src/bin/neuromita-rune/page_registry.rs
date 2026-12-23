//! Static page contributions. The registry owns neither application nor feature state.
use super::{
    pages,
    shell_route::NavigationGroup,
    state::{Page, State},
};
use rune::El;

#[derive(Clone, Copy)]
struct Contribution {
    page: Page,
    group: Option<NavigationGroup>,
    standalone: bool,
    view: fn(&State, bool) -> El,
}

impl Contribution {
    const fn framed(page: Page, group: NavigationGroup, view: fn(&State, bool) -> El) -> Self {
        Self {
            page,
            group: Some(group),
            standalone: false,
            view,
        }
    }
}

const PAGES: &[Contribution] = &[
    Contribution::framed(Page::Home, NavigationGroup::Application, pages::home::view),
    Contribution::framed(
        Page::Settings,
        NavigationGroup::Application,
        pages::settings::view,
    ),
    Contribution {
        page: Page::Sandbox,
        group: Some(NavigationGroup::Application),
        standalone: true,
        view: |s, _| pages::sandbox::view(s),
    },
    Contribution::framed(Page::AiHub, NavigationGroup::Application, |s, _| {
        pages::hub::view(s)
    }),
    Contribution::framed(Page::Releases, NavigationGroup::Resources, |s, _| {
        pages::releases::view(s)
    }),
    Contribution::framed(Page::Gallery, NavigationGroup::Resources, |s, _| {
        pages::gallery::view(s)
    }),
    Contribution::framed(Page::Wiki, NavigationGroup::Resources, |s, _| {
        pages::wiki::view(s)
    }),
    Contribution::framed(Page::Logs, NavigationGroup::Resources, |s, _| {
        pages::logs::view(s)
    }),
    Contribution::framed(Page::About, NavigationGroup::Resources, |s, _| {
        pages::about::view(s)
    }),
    #[cfg(test)]
    Contribution {
        page: Page::ExtensionProbe,
        group: None,
        standalone: false,
        view: extension::view,
    },
];

fn validate(contributions: &[Contribution], required: &[Page]) -> Result<(), String> {
    let registered = contributions
        .iter()
        .map(|entry| entry.page)
        .collect::<Vec<_>>();
    super::shell_route::validate_page_registration(&registered, required)
}

pub(super) fn validate_builtin() -> Result<(), String> {
    validate(PAGES, &Page::ALL)
}

pub(super) fn navigation() -> impl Iterator<Item = (Page, NavigationGroup)> {
    PAGES
        .iter()
        .filter_map(|entry| Some((entry.page, entry.group?)))
}

pub(super) fn render(page: Page, s: &State, animate: bool) -> (El, bool) {
    let entry = PAGES
        .iter()
        .find(|entry| entry.page == page)
        .expect("registered page");
    ((entry.view)(s, animate), entry.standalone)
}

#[cfg(test)]
pub(super) mod extension {
    use super::*;
    use crate::desktop::shell_route::{Mount, MountLease};

    #[derive(Default)]
    pub(in crate::desktop) struct Probe {
        count: u32,
    }

    impl Probe {
        fn advance(&mut self, observed: u32) -> bool {
            if self.count != observed {
                return false;
            }
            self.count += 1;
            true
        }
    }

    impl State {
        fn extension_advance(&mut self, lease: MountLease, observed: u32) -> bool {
            self.admits_mount(lease) && self.extension_probe.advance(observed)
        }
    }

    pub(super) fn view(s: &State, _: bool) -> El {
        let observed = s.extension_probe.count;
        let lease = s
            .mount_lease(Mount::Page(Page::ExtensionProbe))
            .expect("extension mount");
        crate::desktop::components::button(
            "extension-probe",
            format!("{observed}"),
            std::convert::identity,
        )
        .on_press(move |s: &mut State| {
            s.extension_advance(lease, observed);
        })
        .build()
    }

    #[test]
    fn independent_page_contribution_uses_real_shell_mount_and_native_action() {
        use rune::{Env, Runtime};
        let mut state = State::fixture();
        state.navigate(Page::ExtensionProbe);
        let old = state
            .mount_lease(Mount::Page(Page::ExtensionProbe))
            .unwrap();
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let (x, y) = rt
            .find("extension-probe")
            .expect("registered contribution rendered");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.extension_probe.count, 1);
        rt.update(|s, _| {
            s.navigate(Page::Home);
            s.navigate(Page::ExtensionProbe);
        });
        assert!(!rt.state.extension_advance(old, 1));
        assert_eq!(rt.state.extension_probe.count, 1);
        assert!(navigation().all(|(page, _)| page != Page::ExtensionProbe));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_preserves_order_and_rejects_duplicate_or_missing_required_page() {
        assert_eq!(validate_builtin(), Ok(()));
        assert_eq!(
            navigation().map(|(page, _)| page).collect::<Vec<_>>(),
            Page::ALL
        );
        assert_eq!(
            PAGES
                .iter()
                .filter(|entry| entry.standalone)
                .map(|entry| entry.page)
                .collect::<Vec<_>>(),
            [Page::Sandbox]
        );
        let mut duplicate = PAGES.to_vec();
        duplicate.push(PAGES[0]);
        assert_eq!(
            validate(&duplicate, &Page::ALL),
            Err("duplicate page registration: home".into())
        );
        let incomplete = PAGES
            .iter()
            .copied()
            .filter(|entry| entry.page != Page::Settings)
            .collect::<Vec<_>>();
        assert_eq!(
            validate(&incomplete, &Page::ALL),
            Err("missing required page registration: settings".into())
        );
        assert_eq!(validate(PAGES, &[Page::ExtensionProbe]), Ok(()));
    }
}
