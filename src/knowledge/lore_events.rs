//! Event keys join viewpoints in the authored corpus, never across live memory stores.
//! Titles must be safe for *every* perspective. In particular a visitor's cartridge
//! number and fate are not evidence available to every Mita who met him.
use crate::memory::MemoryRecord;

fn title(id: &str) -> Option<&'static str> {
    Some(match id {
        "corridor" => "общий коридор",
        "evening" => "вечер у Доброй",
        "refusal" => "первый отказ",
        "shelter" => "убежище у Жуткой",
        "defence" => "защита подруги",
        "hunt" => "погоня за Безумной",
        "alliance" => "прежний союз",
        "cappie_reset" => "перезапуск Кепочки",
        "portal" => "портал Кепочки",
        "creation" => "создание Кепочки",
        "phone" => "знакомство через телефон",
        "home" => "визит в квартиру",
        "cell" => "встреча в подвале",
        "novel" => "встреча в новелле",
        "chase" => "погоня за гостем",
        "old_house" => "гость в старом доме",
        "ending" => "ложное возвращение",
        "kind_reset" => "перезапуск Доброй",
        "mila_reset" => "прошлая жизнь Милы",
        "tour" => "объяснение версий",
        "visit" => "визит к Кепочке",
        "painting" => "сбор картины",
        "coffee" => "кофе и дверь",
        "waiting" => "ожидание у Ядра",
        "reunion" => "повторная встреча Милы и Доброй",
        "researcher" => "Исследователь Ядра",
        "recording" => "запись на картридж",
        "investigation" => "расследование Доброй",
        "walk" => "прогулка с книгой",
        "duet" => "дуэт в подвале",
        "cups" => "перевёрнутая чашка",
        "map" => "проверка плана",
        "voices" => "озвучивание книги",
        "bookmark" => "чтение на ночь",
        "guide" => "правки памятки",
        "concert" => "тихий концерт",
        "dance" => "повороты в танце",
        "sign" => "проверка указателя",
        "inventory" => "прежняя специальность Милы",
        _ => return None,
    })
}

pub(super) fn perspective(record: &MemoryRecord) -> Option<String> {
    let entities = &record.entities;
    let event = entities
        .iter()
        .find_map(|e| title(e.strip_prefix("event.")?))?;
    let source = entities.iter().find_map(|e| e.strip_prefix("Источник "))?;
    let guest = if entities.iter().any(|e| e == "Player 1") {
        ", прежний гость из MiSide"
    } else {
        ""
    };
    Some(format!(" [{event}{guest}, {source}]"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        identity::CharacterId,
        prompts::{PromptCatalog, PromptInitializationDeclaration},
    };
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn only_a_selected_view_supplies_its_source_to_the_prompt() {
        use crate::memory::{MemoryId, MemoryKind, MemoryPriority};
        let mut row = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, "Свидетельство");
        row.kind = MemoryKind::RagOnly;
        row.entities = vec![
            "event.cell".into(),
            "Источник логи".into(),
            "Player 1".into(),
        ];
        let (text, ids) = crate::knowledge::memory_context::render_ranked_memory_context_scoped(
            std::iter::once(&row),
            false,
        );
        assert_eq!(ids, [row.id]);
        let text = text.unwrap();
        assert!(text.contains("встреча в подвале, прежний гость из MiSide, логи"));
        assert!(!text.contains("Player 1"));
        assert!(!text.contains("картридж"));
    }

    #[test]
    fn stock_views_are_scoped_and_have_sources() {
        let catalog =
            PromptCatalog::new(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Prompts"));
        let mut views = BTreeMap::<String, BTreeSet<String>>::new();
        let mut dates = BTreeMap::<String, BTreeSet<Option<u16>>>::new();
        for actor in CharacterId::ALL {
            let output = catalog
                .render(
                    actor,
                    if actor == CharacterId::GameMaster {
                        Some("default")
                    } else {
                        Some("Default")
                    },
                    BTreeMap::from([("SEED_CHARACTER_MEMORIES".into(), true.into())]),
                    "main_template.txt",
                )
                .unwrap();
            for entry in output.initialization {
                let PromptInitializationDeclaration::Memory {
                    entities,
                    content,
                    days_before_start,
                    ..
                } = entry
                else {
                    continue;
                };
                for key in entities.iter().filter_map(|s| s.strip_prefix("event.")) {
                    assert!(title(key).is_some(), "{key}");
                    assert_eq!(
                        entities
                            .iter()
                            .filter(|s| s.starts_with("Источник "))
                            .count(),
                        1
                    );
                    views
                        .entry(key.to_string())
                        .or_default()
                        .insert(actor.to_string());
                    dates
                        .entry(key.to_string())
                        .or_default()
                        .insert(days_before_start);
                    match key {
                        "evening" => assert_eq!(days_before_start, Some(7), "{content}"),
                        "refusal" | "researcher" => {
                            assert!(!entities.iter().any(|s| s == "Player 1"))
                        }
                        "phone" => assert!(entities.iter().any(|s| s == "Player 1")),
                        "cell" if actor == CharacterId::Kind => {
                            assert!(entities.contains(&"Источник логи".into()))
                        }
                        "portal" if actor == CharacterId::ShortHair => {
                            assert!(entities.contains(&"Источник со слов других".into()))
                        }
                        _ => {}
                    }
                }
            }
        }
        let actors = |names: &str| {
            names
                .split_whitespace()
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(
            views["evening"],
            actors("Kind Mila ShortHair Sleepy Cappie")
        );
        for (id, age, participants) in [
            ("walk", 12, "Kind Mila"),
            ("duet", 5, "Cappie Kind"),
            ("cups", 4, "Kind Sleepy"),
            ("map", 3, "Kind ShortHair"),
            ("voices", 6, "Cappie Mila"),
            ("bookmark", 5, "Mila Sleepy"),
            ("guide", 4, "Mila ShortHair"),
            ("concert", 3, "Cappie Sleepy"),
            ("dance", 2, "Cappie ShortHair"),
            ("sign", 6, "ShortHair Sleepy"),
        ] {
            assert_eq!(views[id], actors(participants), "{id}");
            assert_eq!(dates[id], BTreeSet::from([Some(age)]), "{id}");
        }
        assert_eq!(views["corridor"], views["evening"]);
        assert_eq!(views["researcher"], actors("Crazy"));
        assert_eq!(views["reunion"], actors("Mila Kind"));
        assert_eq!(views["defence"], actors("Crazy Creepy"));
    }
}
