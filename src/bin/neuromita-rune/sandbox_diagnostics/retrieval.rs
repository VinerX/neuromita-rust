//! Inspect retained prompt text only. Marker matches carry no authority.
use super::*;

struct Fragment<'a> {
    name: &'a str,
    text: &'a str,
    closed: bool,
}

fn fragments<'a>(role: &str, text: &'a str) -> Vec<Fragment<'a>> {
    if role != "assistant" {
        return Vec::new();
    }
    let mut result = Vec::new();
    let mut lines = text.split_inclusive('\n');
    let mut offset = 0;
    while let Some(header) = lines.next() {
        let start = offset;
        offset += header.len();
        let Some(name) = header
            .trim()
            .strip_prefix('[')
            .and_then(|v| v.strip_suffix(']'))
        else {
            continue;
        };
        if !matches!(
            name,
            "LONG-TERM MEMORY"
                | "MEMORY ISLANDS"
                | "ENTITY RELATIONS"
                | "RETRIEVED DOCUMENT EVIDENCE"
                | "RETRIEVED TIMELINE EVIDENCE"
        ) {
            continue;
        }
        let close = format!("[/{name}]");

        let mut closed = false;
        for line in lines.by_ref() {
            offset += line.len();
            if line.trim() == close {
                closed = true;
                break;
            }
        }
        result.push(Fragment {
            name,
            text: &text[start..offset],
            closed,
        });
    }
    result
}

pub(super) fn view(s: &State, v: &DiagnosticView, binding: DiagnosticBinding) -> El {
    let mut body=col().key("diagnostic-retrieval").w_full().grow(1.0).min_h(0.0).padding(12.0).gap(10.0)
        .scroll(ScrollSpec::default())
        .child(sk::hint(local(s,
            "Разделы по меткам в сохранённом запросе. Оценки поиска и порядок до повторного ранжирования в трассе отсутствуют.",
            "Sections identified by markers in the saved prompt. Retrieval scores and pre-reranking order are unavailable.")).wrap());
    let Some(prompt) = &v.prompt else {
        return body.child(sk::hint(local(
            s,
            "Запрос не сохранён.",
            "Prompt unavailable.",
        )));
    };
    let mut found = false;
    let mut partial = prompt.messages_truncated;
    for (position, message) in prompt.messages.iter().enumerate() {
        partial |= message.text.truncated;
        let parts = fragments(&message.role, &message.text.text);
        if parts.is_empty() {
            continue;
        }
        found = true;
        let source = position + usize::from(prompt.system_instruction.is_some());
        let index = message.index + usize::from(prompt.system_instruction.is_some());
        let title = format!(
            "{} #{} · {}",
            local(s, "Открыть сообщение", "Open prompt message"),
            index + 1,
            message.role
        );
        body = body.child(
            sk::button(
                &format!("diagnostic-rag-source-{source}"),
                title,
                None,
                false,
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                let Some(ui) = DiagnosticsUi::at(s, binding) else {
                    return;
                };
                let Some(view) = ui.view.clone() else { return };
                let format = ui.format;
                let tree = tree(s, &view, format);
                let Some(target) = tree
                    .blocks
                    .iter()
                    .position(|b| matches!(b.kind,BlockKind::Message(i) if i==source))
                else {
                    return;
                };
                if let Some(ui) = DiagnosticsUi::at(s, binding) {
                    ui.select_section(Section::Prompt);
                    ui.select_block(target, Some(tree.messages[source].group));
                    tx.scroll_into_view(format!("diagnostic-block-{target}"));
                }
            })
            .build(),
        );
        for part in parts {
            partial |= !part.closed;
            body = body
                .child(label(part.name, 13.0, 600.0, GREEN))
                .child(code(part.text, "", false));
        }
    }
    if partial {
        body = body.child(
            sk::hint(local(
                s,
                "Сохранены не все сообщения или разделы. Выборка может быть неполной.",
                "Some messages or sections are incomplete. Results may be partial.",
            ))
            .wrap(),
        );
    }
    if !found {
        body = body.child(
            sk::hint(local(
                s,
                "В сохранённой части запроса метки RAG и памяти не найдены.",
                "No RAG or memory markers in the retained prompt.",
            ))
            .wrap(),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_sections_preserve_order_source_and_incomplete_tail() {
        let first = "[LONG-TERM MEMORY]\r\nПример\r\n[/LONG-TERM MEMORY]\r\n";
        let last = "[RETRIEVED TIMELINE EVIDENCE]\nevent=abc text=…";
        let text = format!("{first}{last}");
        let parts = fragments("assistant", &text);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].text, first);
        assert!(parts[0].closed);
        assert_eq!(parts[1].text, last);
        assert!(!parts[1].closed);
        assert!(fragments("user", &text).is_empty());
        assert!(fragments("assistant", "quoted [MEMORY ISLANDS]").is_empty());
    }
}
