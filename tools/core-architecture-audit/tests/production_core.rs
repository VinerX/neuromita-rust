use std::{path::Path, process::Command};

#[test]
fn production_core_has_no_module_cycles() {
    let output = Command::new(env!("CARGO_BIN_EXE_core-architecture-audit"))
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/lib.rs"))
        .output()
        .expect("audit the production Core");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph = String::from_utf8(output.stdout).unwrap();
    let order = graph
        .lines()
        .find_map(|line| line.strip_prefix("ORDER\t"))
        .expect("Core topological order");
    for module in [
        "timeline",
        "character",
        "game_context",
        "generation",
        "request",
    ] {
        assert!(
            order.split('\t').any(|name| name == module),
            "missing production module {module}"
        );
    }
}
