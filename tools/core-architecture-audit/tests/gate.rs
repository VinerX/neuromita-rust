use std::{path::Path, process::Command};

fn audit(fixture: &str) -> std::process::Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture)
        .join("lib.rs");
    Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
        .arg(root)
        .output()
        .expect("run architecture audit")
}

#[test]
fn resolves_relative_paths_and_root_reexports() {
    let output = audit("acyclic");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("EDGE\ta\tb\t"));
    assert!(!stdout.contains("EDGE\tb\ta\t"));
    assert!(stdout.contains("ORDER\tb\ta"));
}

#[test]
fn rejects_a_relative_dependency_cycle() {
    let output = audit("cycle");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("dependency cycle group:"));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("EDGE\ta\tb\t"));
    assert!(stdout.contains("EDGE\tb\ta\t"));
    assert!(!stdout.contains("ORDER\t"));
}

#[test]
fn desktop_execution_dependencies_are_acyclic_and_contracts_are_a_leaf() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../src/bin/desktop-common/mod.rs");
    let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
        .arg(root)
        .output()
        .expect("run desktop architecture audit");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let graph = String::from_utf8(output.stdout).unwrap();
    assert!(graph.lines().any(|line| line == "NODE\tcontracts"));
    assert!(!graph.lines().any(|line| line.starts_with("EDGE\tcontracts\t")), "desktop contracts depend on an execution module");
    assert!(!graph.lines().any(|line| line.split('\t').nth(2) == Some("runtime") && line.starts_with("EDGE\t")), "desktop execution module depends on its composition root");
}

#[test]
fn active_desktop_and_rune_do_not_bypass_the_instance_presenter() {
    for name in ["desktop-common", "neuromita-rune"] {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../src/bin").join(name).join("mod.rs");
        let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
            .arg(root).arg("--desktop-boundary").output().expect("run desktop boundary audit");
        assert!(output.status.success(), "{}: {}", name, String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn desktop_boundary_rejects_global_calls_but_not_test_fixtures() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for (name, success) in [("desktop-boundary-ok", true), ("desktop-boundary-bypass", false)] {
        let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
            .arg(fixtures.join(name).join("lib.rs")).arg("--desktop-boundary")
            .output().expect("run boundary fixture");
        assert_eq!(output.status.success(), success, "{}", String::from_utf8_lossy(&output.stderr));
        if !success {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("neuromita::api::MemoryTransferApi"));
            assert!(stderr.contains("neuromita::settings::SettingsApi"));
            assert!(stderr.contains("neuromita::finetune::FineTuneStore"));
            assert!(stderr.contains("neuromita::finetune::FineTuneCollector"));
            assert!(stderr.contains("neuromita::updater::check::download_native_update"));
            assert!(stderr.contains("neuromita::updater::install::prepare_reviewed_native_update"));
        }
    }
}


#[test]
fn rune_features_have_only_local_or_explicit_contract_dependencies() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../src/bin/neuromita-rune/mod.rs");
    let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
        .arg(root).arg("--rune-feature-boundary").output().expect("run Rune feature boundary audit");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn rune_feature_boundary_rejects_root_sibling_and_transport_access() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for (name, success) in [("rune-feature-boundary-ok", true), ("rune-feature-boundary-bypass", false)] {
        let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
            .arg(fixtures.join(name).join("lib.rs")).arg("--rune-feature-boundary").output().expect("run Rune feature fixture");
        assert_eq!(output.status.success(), success, "{}", String::from_utf8_lossy(&output.stderr));
        if !success {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("Rune model catalog dependency bypass"));
            assert!(stderr.contains("Rune shared control dependency bypass"));
            assert!(stderr.contains("Rune view owner field bypass"));
            assert!(stderr.contains("Rune character data renderer bypass"));
            assert!(stderr.lines().any(|line| line.contains("Rune view owner method bypass") && line.ends_with("chat().composer()")));
            assert!(stderr.lines().any(|line| line.contains("Rune view owner method bypass") && line.ends_with("chat().operations()")));
            assert!(stderr.contains("super::session::SessionSlot"));
            assert!(stderr.contains("neuromita::settings::Settings"));
            assert!(stderr.lines().filter(|line| line.contains("Rune view owner field bypass") && line.ends_with("api_ui")).count() >= 7);
            for field in ["cloud_voice_ui", "gallery_ui", "release_ui", "log_ui", "sandbox_ui", "wiki_ui", "tab_scroll", "mcp_ui", "web_ui", "knowledge_ui", "reminders_ui", "numeric_ui", "beat_cache_folder_work", "beat_ui", "update_ui", "settings_ui", "pending_language", "engine_ui", "games_ui", "characters_ui", "api_ui", "hub", "speech", "chat", "settings"] {
                assert!(stderr.lines().any(|line| line.contains("Rune view owner field bypass") && line.ends_with(field)), "missing field bypass: {field}");
            }

            for path in ["crate::desktop::state::State", "super::super::pages::sandbox", "super::other::Private", "super::model_operations::HubOperations", "crate::desktop_common::runtime::DesktopRuntime", "crate::desktop_common::contracts::Command", "rune::StateAccess", "super::features::speech", "rune::Runtime", "rune::TextEdit", "crate::desktop_common::contracts::ChatOrigin", "super::super::numeric_policy", "crate::desktop_common::contracts::capture::Action", "crate::desktop::components::scoped_combobox::ScopedComboboxState", "rune::ImageCache", "super::surface::CameraSettingsSurface", "crate::desktop::features::capture::CameraSettingsSurface", "super::super::capture::CaptureFeature", "rune::RetainedRegion", "rune::TextStyle", "rune::Shape", "crate::desktop_common::contracts::CharacterMemoryAction", "crate::desktop::character_memory_graph::GraphBrowser", "rune::AppHandle", "rune::Tx", "crate::desktop_common::cloud_tasks::remote_message", "crate::desktop_common::contracts::RemoteVoiceAction", "rune::FileDialogOptions", "crate::desktop_common::contracts::CharacterHistoryAction", "rune::Image", "crate::desktop_common::contracts::InspectorAction", "super::surface::VoiceSettingsSurface", "crate::desktop::api_parameters", "rune_kit::headless::SelectState", "crate::desktop::api_state::ApiUi", "rune::SecretInput", "crate::desktop_common::contracts::PresetEditorAction", "crate::desktop_common::contracts::dataset::Action", "rune_kit::ComboboxState", "rune::LiveText", "crate::desktop_common::contracts::NativeUpdateOperation", "crate::desktop::resource_state::FolderWork", "crate::desktop_common::contracts::game::Request", "rune_kit::AnsiLog", "crate::desktop::log_reader::LogCursor", "crate::desktop::state::Page", "rune::Color", "rune::ScrollPos", "rune_kit::Kit", "rune::Key"] {
                assert!(stderr.contains(path), "missing rejection of {path}: {stderr}");
            }
        }
    }
}

#[test]
fn rune_dependency_graph_separates_features_and_preserves_adapter_edges() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.join("../../src/bin/neuromita-rune/mod.rs");
    let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
        .arg(root).arg("--rune-dependency-graph").output().expect("run Rune graph");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let graph = String::from_utf8(output.stdout).unwrap();
    for node in ["features::chat\tfeature", "features::session\tshared", "state\tcomposition", "pages\tsurface-or-adapter"] {
        assert!(graph.lines().any(|line| line == format!("RUNE_NODE\t{node}")), "missing {node}");
    }
    assert!(graph.lines().any(|line| line.starts_with("RUNE_IMPL_EDGE\tfeatures::history\tfeatures::session")));
    assert!(graph.lines().any(|line| line.starts_with("RUNE_IMPL_EDGE\tfeatures::model_browser\tmodel_catalog")));
    assert!(graph.lines().any(|line| line.starts_with("RUNE_EDGE\tpages\tstate\t")));
    assert!(graph.lines().any(|line| line.starts_with("RUNE_IMPL_ORDER\t")));
}

#[test]
fn rune_noncomposition_dependencies_are_acyclic() {
    use std::collections::{BTreeMap, BTreeSet};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../src/bin/neuromita-rune/mod.rs");
    let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
        .arg(root).arg("--rune-dependency-graph").output().expect("run Rune graph");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let graph = String::from_utf8(output.stdout).unwrap();
    let mut remaining = graph.lines().filter_map(|line| {
        let mut fields = line.split('\t');
        if fields.next()? != "RUNE_NODE" { return None; }
        let name = fields.next()?;
        let role = fields.next()?;
        (!matches!(role, "external" | "composition")).then_some(name)
    }).collect::<BTreeSet<_>>();
    assert!(remaining.contains("character_data"));
    assert!(remaining.contains("character_memory_graph"));
    let mut edges = BTreeMap::<&str, BTreeSet<&str>>::new();
    for line in graph.lines() {
        let mut fields = line.split('\t');
        if fields.next() != Some("RUNE_EDGE") { continue; }
        let (Some(from), Some(to)) = (fields.next(), fields.next()) else { continue; };
        if remaining.contains(from) && remaining.contains(to) { edges.entry(from).or_default().insert(to); }
    }
    while let Some(next) = remaining.iter().find(|node| {
        edges.get(*node).is_none_or(|deps| deps.is_disjoint(&remaining))
    }).copied() {
        remaining.remove(next);
    }
    assert!(remaining.is_empty(), "Rune noncomposition cycle or dependency on cycle: {remaining:?}");
}

#[test]
fn rune_dependency_graph_rejects_implementation_reverse_edges_and_cycles() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rune-feature-boundary-bypass/lib.rs");
    let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
        .arg(root).arg("--rune-dependency-graph").output().expect("run Rune graph fixture");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Rune feature dependency bypass"));
    assert!(stderr.contains("Rune implementation reverse dependency"));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rune-feature-graph-cycle/lib.rs");
    let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
        .arg(root).arg("--rune-dependency-graph").output().expect("run cyclic Rune fixture");
    assert_eq!(output.status.code(), Some(1));
    let graph = String::from_utf8(output.stdout).unwrap();
    assert!(graph.contains("RUNE_IMPL_EDGE\tfeatures::first\tfeatures::second"));
    assert!(graph.contains("RUNE_IMPL_EDGE\tfeatures::second\tfeatures::first"));
    assert!(!graph.contains("RUNE_IMPL_ORDER\t"));
    assert!(String::from_utf8(output.stderr).unwrap().contains("Rune implementation dependency cycle"));
}
