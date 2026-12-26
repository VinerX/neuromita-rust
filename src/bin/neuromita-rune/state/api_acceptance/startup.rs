use super::*;

#[test]
#[ignore = "headless Rune round trips with a deliberately stalled HTTP peer"]
fn settings_round_trip_while_model_discovery_is_waiting() {
    use crate::desktop::settings_state::Edit;
    use neuromita::generation::{PresetProtocol, SecretKey, preset_probe::PresetProbe};
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let profile =
        Profile(std::env::temp_dir().join(format!("rune-probe-latency-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&profile.0).unwrap();
    let (mut rt, rx) = open_with_capture(&profile, None);
    tap(&mut rt, "api-add");
    wait_for(&mut rt, &rx, |s| {
        s.api_ui.selected.is_some() && !s.api_ui.busy() && s.settings.is_some()
    });
    let id = rt.state.api_ui.selected.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let commands = rt.state.runtime.as_ref().unwrap().commands.clone();
    let mut measure = |label: &str| {
        let mut samples = Vec::new();
        for _ in 0..20 {
            let next = !rt.state.settings.as_ref().unwrap().values.voice.in_launcher;
            let start = Instant::now();
            rt.update(|s, _| s.edit_settings(Edit::VoiceInChat(next)));
            assert!(rt.state.settings_ui.pending.is_some());
            let deadline = start + Duration::from_secs(10);
            while rt.state.settings_ui.pending.is_some()
                || rt.state.settings.as_ref().unwrap().values.voice.in_launcher != next
            {
                let event = rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
                assert!(
                    !matches!(event, Update::PresetChecked(41, _)),
                    "probe already finished"
                );
                if event.rune_route().is_some() {
                    rt.update_if(|s, tx| s.apply_rendered(event, tx));
                }
            }
            let receipt = start.elapsed().as_micros();
            rt.frame(0.016);
            samples.push((receipt, start.elapsed().as_micros()));
        }
        let percentiles = |mut values: Vec<u128>| {
            values.sort_unstable();
            (values[9], values[18], values[19])
        };
        eprintln!(
            "{label} receipt_us={:?} frame_us={:?} (p50,p95,max)",
            percentiles(samples.iter().map(|s| s.0).collect()),
            percentiles(samples.iter().map(|s| s.1).collect())
        );
    };
    measure("idle");
    let probe = PresetProbe {
        protocol: PresetProtocol::Gemini,
        endpoint: format!("http://{}/v1", listener.local_addr().unwrap()),
        key: Some(SecretKey::new("fixture-key")),
    };
    commands
        .try_send(Command::CheckPreset(41, id, probe))
        .unwrap();
    let _stalled = accept_probe_stream(&listener);
    measure("waiting");
}

#[test]
fn desktop_core_queues_updates_before_first_frame_only_for_consented_profiles() {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let profile =
        Profile(std::env::temp_dir().join(format!("rune-start-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&profile.0).unwrap();
    let host = rune::App::new(rune::AppSpec::new(
        "Early startup",
        (1120.0, 680.0),
        State::fixture,
        crate::desktop::view,
    ));
    let handle = host.handle();
    let data = profile.0.clone();
    let host = host.init(move || {
        let mut state = State::fixture();
        state.config = Some(LiveConfig {
            launcher: neuromita::launcher::LauncherConfig::new(&data),
            data: data.clone(),
            model: None,
        });
        state.handle = Some(handle);
        state.start_core();
        state.start_launcher();
        assert!(state.runtime.is_none() && state.launcher_owner.is_none());
        state.preview = false;
        state.onboarding = onboarding::startup_state(&data).unwrap();
        assert!(state.onboarding.requires_consent);
        state.start_core();
        state.start_launcher();
        assert!(state.runtime.is_none() && state.launcher_owner.is_none());
        assert!(!data.join("timeline.sqlite3").exists());
        onboarding::accept(&data, "ru").unwrap();
        state.onboarding = onboarding::startup_state(&data).unwrap();
        state.start_core();
        let first = state.runtime.as_ref().unwrap().game_link_address.clone();
        state.start_core();
        assert!(std::sync::Arc::ptr_eq(
            &first,
            &state.runtime.as_ref().unwrap().game_link_address
        ));
        assert!(state.launcher_owner.is_none());
        state
    });
    let mut rt = host.headless_runtime((1120.0, 680.0), Env::new(true, 1.0));
    let deadline = Instant::now() + Duration::from_secs(30);
    while rt
        .state
        .runtime
        .as_ref()
        .unwrap()
        .game_link_address
        .get()
        .is_none()
    {
        assert!(
            Instant::now() < deadline,
            "core did not start before first frame"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    while rt.state.chat.conversation().snapshot().is_none() {
        assert!(
            Instant::now() < deadline,
            "first snapshot did not reach Rune"
        );
        rt.frame(0.016);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(rt.state.connection, Connection::Connected(_)));
    assert!(rt.state.settings.is_some());
    assert!(rt.state.launcher_owner.is_none());
}

#[test]
#[ignore = "requires an isolated populated QA profile and a headless GPU"]
fn desktop_first_history_frame_benchmark() {
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let data = std::path::PathBuf::from(std::env::var_os("NEUROMITA_TEST_STARTUP_COPY").unwrap());
    assert!(data.join(".startup-test-copy").is_file());
    let early = match std::env::var("NEUROMITA_TEST_BOOT_ORDER").unwrap().as_str() {
        "early" => true,
        "ready" => false,
        _ => panic!("expected early or ready"),
    };
    let _logging = neuromita::diagnostics::init().unwrap();
    let start = Instant::now();
    let opts = crate::desktop::options::Options::parse(vec![
        "--sandbox".into(),
        "--data-dir".into(),
        data.to_str().unwrap().into(),
    ])
    .unwrap();
    let onboarding = opts.onboarding;
    assert!(!onboarding.requires_consent && !onboarding.requires_guide);
    let host = rune::App::new(crate::desktop::desktop_spec());
    let handle = host.handle();
    let ready = handle.clone();
    let mut rt = host
        .init(move || {
            let mut s = State::from_options(opts, onboarding, handle);
            if early {
                s.start_core();
            }
            s
        })
        .on_ready(move |_| {
            if !early {
                ready.update(|s, _| s.start_core());
            }
        })
        .headless_runtime_with_on_ready((1120.0, 680.0), Env::new(true, 1.0));
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(&gpu.device, 1120, 680);
    let mut first = None;
    loop {
        rt.frame(0.016);
        let visible = rt.state.chat.conversation().snapshot().filter(|snapshot| {
            snapshot.messages.iter().any(|message| {
                rt.presented(&message.event_id.0.to_string())
                    .is_some_and(|(bounds, _)| {
                        bounds[3] > 0.0 && bounds[1] < 680.0 && bounds[1] + bounds[3] > 0.0
                    })
            })
        });
        if first.is_none() || visible.is_some() {
            let count = visible.map(|s| s.messages.len());
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
            let pixels = target.read(&gpu.device);
            assert!(!pixels.is_empty());
            let now = start.elapsed();
            let first = first.get_or_insert(now);
            if let Some(count) = count {
                eprintln!(
                    "offscreen first_us={} visible_us={} count={}",
                    first.as_micros(),
                    now.as_micros(),
                    count
                );
                if std::env::var_os("NEUROMITA_TEST_WAIT_WORKERS").is_some() {
                    std::thread::sleep(Duration::from_secs(12));
                }
                break;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "history not visible"
        );
        std::thread::sleep(Duration::from_millis(8));
    }
}
