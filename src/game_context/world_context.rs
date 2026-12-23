use std::{collections::BTreeMap, sync::LazyLock};

use serde::Deserialize;

use crate::identity::CharacterId;

#[derive(Deserialize)]
struct House {
    default_context: String,
    character_contexts: BTreeMap<CharacterId, String>,
}

static HOUSES: LazyLock<BTreeMap<String, House>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("world_contexts.json"))
        .expect("embedded Unity house contexts")
});

pub(super) fn resolve(scene: &str, character: CharacterId) -> Option<&'static str> {
    if character.runtime_profile().visual_novel {
        return None;
    }
    let key = scene
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect::<String>();
    let house = HOUSES.get(&key)?;
    Some(
        house
            .character_contexts
            .get(&character)
            .unwrap_or(&house.default_context),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_house_has_independent_owner_former_owner_and_visitor_views() {
        let home = resolve("CrazyHouse", CharacterId::Crazy).unwrap();
        let former = resolve("crazy_house", CharacterId::Kind).unwrap();
        let visitor = resolve("CRAZY HOUSE", CharacterId::Mila).unwrap();
        assert!(home.starts_with("This is your home."));
        assert!(former.contains("used to belong to you"));
        assert!(visitor.starts_with("You are visiting"));
        assert_eq!(resolve("CrazyHouse", CharacterId::Crazy), Some(home));
        assert_eq!(resolve("CrazyHouse", CharacterId::TwoD), None);
        assert_eq!(resolve("Unmapped", CharacterId::Crazy), None);
    }
}
