//! Escape control markers when embedding untrusted text in a prompt.

pub(crate) fn neutralize(text: &str) -> String {
    static CONTROL_TAGS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)\[\s*/?\s*(?:NeuroMita World State|MiSide World State|Unity Runtime Rules|",
            r"Unity Runtime Capabilities|Unity Intent Contract|Unity Static Catalog|Unity Runtime Events|",
            r"Unity Scene Mechanics|Character World Context|Shared Unity World Info|SKILLS|LOADED SKILLS|",
            r"Active Cognitive Effects|Recent Effect Aftermath|Cognitive Effect|SYSTEM|SYSTEM INFO|",
            r"GAME_MASTER_DIRECTIVE|GAME_MASTER_TASK|INSTRUCTION|MANDATORY|LIVE GAME SNAPSHOT|Cognitive Effect Changes|GAME_MASTER|GAME MASTER|System State|Behavior State|Current State|HISTORY SUMMARY|SPEAKER)\s*\]",
            r"|\[\s*/\s*[^\[\]\n]{0,48}\]",
        )).expect("valid prompt control tag pattern")
    });
    let text = CONTROL_TAGS.replace_all(text, |matched: &regex::Captures<'_>| {
        matched[0].replace('[', "⟦").replace(']', "⟧")
    });
    text.into_owned()
}
