use std::{path::Path, process::Command};

fn audit(root: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(root))
        .arg("--game-link-boundary")
        .output()
        .expect("audit GameLink access to Core")
}

#[test]
fn production_game_link_uses_instance_services() {
    let output = audit("../../src/lib.rs");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn permits_injected_services_and_ignores_test_only_and_unrelated_calls() {
    let output = audit("tests/fixtures/game-link-boundary-ok/lib.rs");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn rejects_static_core_access_in_game_link_and_nested_modules() {
    let output = audit("tests/fixtures/game-link-boundary-bypass/lib.rs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{errors}");
    for violation in [
        "lib.rs:4: crate::api::MemoryTransferApi",
        "lib.rs:7: crate::api::ChatApi::send",
        "lib.rs:8: crate::settings::SettingsApi::snapshot",
        "lib.rs:12: crate::runtime::current",
        "lib.rs:13: crate::settings::*",
        "lib.rs:16: crate::api::GraphMaintenanceApi::reindex_available",
        "lib.rs:18: crate::runtime::current",
    ] {
        assert!(errors.contains(violation), "missing {violation} in {errors}");
    }
}

#[test]
fn rejects_missing_game_link_module() {
    let output = audit("tests/fixtures/acyclic/lib.rs");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing production module game_link"));
}
