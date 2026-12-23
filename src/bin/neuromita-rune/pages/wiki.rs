use super::super::{
    components::button,
    state::{Page, State},
    theme::*,
    wiki_state::WikiIntent,
};
use neuromita::onboarding::wiki;
use rune::{El, ScrollSpec, col, row};
use rune_kit::Markdown;

fn local(s: &State, ru: &str, en: &str) -> String {
    if s.locale.as_str() == "ru" {
        ru.into()
    } else {
        en.into()
    }
}

pub(in crate::desktop) fn view(s: &State) -> El {
    let Some(read) = s.wiki_read() else {
        return rune::el();
    };
    let binding = read.binding;
    let code = if read.russian { "ru" } else { "en" };
    let current = read.current;
    let document = current.document(code);
    let picker = col()
        .w(225.0)
        .gap(8.0)
        .children(wiki::ARTICLES.iter().map(|article| {
            let target = article.id;
            let item = button(
                &format!("wiki-nav-{target}"),
                article.title(code).into(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.wiki_intent(binding, WikiIntent::Open(target), tx)
            })
            .build();
            if target == current.id {
                item.current(rune::Current::Page)
            } else {
                item
            }
        }));
    let mut article = col()
        .min_w(0.0)
        .w_full()
        .gap(10.0)
        .child(col().key("wiki-article-top").h(1.0));
    if current.id == "index.md" {
        article = article.child(col().equal_columns(2).gap(8.0).children(
            wiki::HOME_CARDS.iter().enumerate().map(|(i, card)| {
                let target = card.destination;
                button(
                    &format!("wiki-card-{i}"),
                    card.title(code).into(),
                    std::convert::identity,
                )
                .description(card.body(code))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.wiki_intent(binding, WikiIntent::Open(target), tx)
                })
                .build()
            }),
        ));
    }
    article = article.child(
        Markdown::new(document.markdown.as_str())
            .block_keys(
                document
                    .sections
                    .iter()
                    .map(|s| (s.offset, format!("wiki-anchor-{}", s.anchor)))
                    .collect::<Vec<_>>(),
            )
            .on_link_tx(move |s: &mut State, target, tx| {
                s.wiki_intent(binding, WikiIntent::Open(target), tx)
            })
            .link_menu(false)
            .selectable(true)
            .build(&kit())
            .key(format!("wiki-document-{}", current.id)),
    );
    col()
        .key("page-wiki")
        .w_full()
        .h_full()
        .padding(PAGE_PAD)
        .gap(14.0)
        .fill(c(BACKGROUND))
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(heading(s.t(Page::Wiki.title())).grow(1.0))
                .child(
                    button(
                        "wiki-back",
                        local(s, "Назад", "Back"),
                        std::convert::identity,
                    )
                    .disabled(!read.can_back)
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.wiki_intent(binding, WikiIntent::Back, tx)
                    })
                    .build(),
                )
                .child(
                    button(
                        "wiki-forward",
                        local(s, "Вперёд", "Forward"),
                        std::convert::identity,
                    )
                    .disabled(!read.can_forward)
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.wiki_intent(binding, WikiIntent::Forward, tx)
                    })
                    .build(),
                )
                .children([true, false].map(|russian| {
                    let selected = read.russian == russian;
                    let key = if russian {
                        "wiki-language-ru"
                    } else {
                        "wiki-language-en"
                    };
                    let title = if russian { "Русский" } else { "English" };
                    let item = button(key, title.into(), |visual| {
                        if selected {
                            visual.fill(c(ACCENT_SOFT)).border(1.0, c(ACCENT_BORDER))
                        } else {
                            visual
                        }
                    })
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.wiki_intent(binding, WikiIntent::Language(russian), tx)
                    })
                    .build();
                    if selected {
                        item.current(rune::Current::True)
                    } else {
                        item
                    }
                })),
        )
        .children(read.error.map(|error| {
            label(error, 13.0, 450.0, DANGER)
                .key("wiki-link-error")
                .wrap()
        }))
        .child(
            row().grow(1.0).min_h(0.0).gap(14.0).child(picker).child(
                panel()
                    .key("wiki-scroll")
                    .grow(1.0)
                    .min_h(0.0)
                    .min_w(0.0)
                    .padding(20.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                        ..Default::default()
                    })
                    .child(article),
            ),
        )
}
