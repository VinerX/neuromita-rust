//! Prevent the two reverse edges that tied Unity domain code to provider policy.
use std::path::Path;

fn check(path: &Path, forbidden: &[&str]) {
    if path.is_dir() {
        for entry in path.read_dir().unwrap() {
            check(&entry.unwrap().path(), forbidden);
        }
    } else if path.extension().is_some_and(|ext| ext == "rs") {
        let source = std::fs::read_to_string(path).unwrap();
        let code = source
            .lines()
            .map(|line| line.split("//").next().unwrap())
            .collect::<String>()
            .split_whitespace()
            .collect::<String>();
        for module in forbidden {
            for prefix in ["::", "{", ","] {
                assert!(
                    !code.contains(&format!("{prefix}{module}::")),
                    "{} depends on {module}",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn game_context_is_independent_of_generation_and_timeline_of_game_context() {
    check(Path::new("src/game_context.rs"), &["generation"]);
    check(Path::new("src/game_context"), &["generation"]);
    check(Path::new("src/timeline"), &["game_context"]);
}
