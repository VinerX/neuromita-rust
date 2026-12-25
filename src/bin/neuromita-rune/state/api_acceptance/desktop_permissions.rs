use super::*;
use crate::desktop::settings_state::Tab;
use neuromita::settings::SettingsArea;

#[test]
fn request_archive_requires_local_consent_and_can_be_disabled_after_restart() {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let profile =
        Profile(std::env::temp_dir().join(format!("rune-archive-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&profile.0).unwrap();
    for (pass, enabled) in [false, true, false].into_iter().enumerate() {
        let (mut rt, rx) = open_with_capture(&profile, None);
        wait_for(&mut rt, &rx, |s| s.standard_editable());
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .request_archive
                .enabled,
            enabled
        );
        use neuromita::settings::ArchiveRetention;
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .request_archive
                .retention,
            if pass == 0 {
                ArchiveRetention::Manual
            } else {
                ArchiveRetention::Week
            }
        );
        if pass == 2 {
            break;
        }
        rt.update_if(|s, _| {
            s.select_settings_tab(Tab::General);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap_select_option(&mut rt, "settings-section-privacy");
        if pass == 0 {
            tap_select_option(&mut rt, "archive-retention-week");
            wait_for(&mut rt, &rx, |s| {
                s.standard_editable()
                    && s.settings.as_ref().is_some_and(|snapshot| {
                        snapshot.values.request_archive.retention == ArchiveRetention::Week
                            && !snapshot.values.request_archive.enabled
                            && snapshot.persisted_revision == Some(snapshot.revision)
                    })
            });
        }
        tap_select_option(&mut rt, "settings-request-archive");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings.as_ref().is_some_and(|snapshot| {
                    snapshot.values.request_archive.enabled != enabled
                        && snapshot.persisted_revision == Some(snapshot.revision)
                })
        });
    }
}

#[test]
fn desktop_permissions_persist_through_rune_controls() {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let profile =
        Profile(std::env::temp_dir().join(format!("rune-permissions-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&profile.0).unwrap();
    let (mut rt, rx) = open_with_capture(&profile, None);
    wait_for(&mut rt, &rx, |s| s.standard_editable());
    rt.update_if(|s, _| {
        s.select_settings_tab(Tab::Section(SettingsArea::Games));
        true
    });
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    let initial = rt.state.settings.as_ref().unwrap().values.clone();
    assert!(initial.game_link.desktop_allowed);
    assert!(!initial.game_link.desktop_watch_allowed);
    Screenshots::new().capture_at(&mut rt, "desktop-access", Some("desktop-watch-allowed"));
    for (key, connect, watch) in [
        ("desktop-watch-allowed", true, true),
        ("desktop-allowed", false, true),
    ] {
        tap_select_option(&mut rt, key);
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings.as_ref().is_some_and(|snapshot| {
                    snapshot.values.game_link.desktop_allowed == connect
                        && snapshot.values.game_link.desktop_watch_allowed == watch
                        && snapshot.persisted_revision == Some(snapshot.revision)
                })
        });
    }
    drop(rt);
    drop(rx);
    let (mut rt, rx) = open_with_capture(&profile, None);
    wait_for(&mut rt, &rx, |s| s.standard_editable());
    let saved = &rt.state.settings.as_ref().unwrap().values;
    assert!(!saved.game_link.desktop_allowed);
    assert!(saved.game_link.desktop_watch_allowed);
    assert_eq!(saved.capture, initial.capture);
}
