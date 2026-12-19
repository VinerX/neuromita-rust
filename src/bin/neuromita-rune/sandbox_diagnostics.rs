use super::{settings_kit as sk, state::{State, ChatSurfaceStamp}, theme::*};
use neuromita::request::{BoundedText, DiagnosticView};
use rune::{El, ScrollSpec, TextEdit, TextStyle, col, row, text_input};
use rune_kit::Dialog;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Prompt,
    Request,
    Response,
    Usage,
    Lifecycle,
    All,
}

#[derive(Default)]
pub(super) struct DiagnosticsUi {
    pub open: bool,
    session: Option<Uuid>,
    revision: u64,
    ready: bool,
    view: Option<Arc<DiagnosticView>>,
    section: Section,
    search: TextEdit,
    selected: usize,
    format: bool,
}

#[derive(Clone, Copy)]
struct DiagnosticBinding { surface: ChatSurfaceStamp, session: Uuid, revision: u64 }

impl DiagnosticsUi {
    #[cfg(test)]
    pub fn begin(&mut self, ticket: Uuid) {
        self.begin_at(ticket, Section::Prompt);
    }
    pub fn begin_at(&mut self, ticket: Uuid, section: Section) {
        *self = Self { open: true, session: Some(ticket), section, format: true, ..Default::default() };
    }
    pub fn observe(&mut self, ticket: Uuid, view: Option<Arc<DiagnosticView>>) -> bool {
        if !self.open || self.ready || self.session != Some(ticket) { return false; }
        self.ready = true;
        self.view = view;
        self.changed();
        true
    }
    pub fn ready(&self) -> bool { self.ready }
    #[cfg(test)]
    pub fn view(&self) -> Option<&DiagnosticView> { self.view.as_deref() }
    fn changed(&mut self) { self.revision = self.revision.checked_add(1).expect("diagnostic publication exhausted"); }
    fn binding(&self, s: &State) -> Option<DiagnosticBinding> {
        self.session.filter(|_| self.open).map(|session| DiagnosticBinding { surface: s.chat_surface_stamp(), session, revision: self.revision })
    }
    fn admits(&self, binding: DiagnosticBinding) -> bool {
        self.open && self.session == Some(binding.session) && self.revision == binding.revision
    }
    fn at(s: &mut State, binding: DiagnosticBinding) -> Option<&mut Self> {
        if !s.chat_surface_current(binding.surface) || !s.sandbox_ui.diagnostics.admits(binding) { return None; }
        Some(&mut s.sandbox_ui.diagnostics)
    }
    fn close(s: &mut State, binding: DiagnosticBinding) {
        if s.chat_surface_current(binding.surface) && s.sandbox_ui.diagnostics.session == Some(binding.session) {
            s.sandbox_ui.diagnostics = Self::default();
        }
    }
    fn select_section(&mut self, section: Section) { if self.section != section { self.section=section; self.selected=0; self.changed(); } }
    fn select(&mut self, selected: usize) { if self.selected != selected { self.selected=selected; self.changed(); } }
}

struct Block { title: String, text: String }
fn json(value: &impl serde::Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|e|e.to_string())
}
fn local(s:&State, ru:&str, en:&str)->String { if s.locale.as_str()=="ru" {ru.into()} else {en.into()} }
fn bounded(s:&State, value:&BoundedText, format:bool)->String {
    let mut text=if format && !value.truncated {
        serde_json::from_str::<serde_json::Value>(&value.text).ok().map(|v|json(&v)).unwrap_or_else(||value.text.clone())
    } else {value.text.clone()};
    if value.truncated { text.push_str(&format!("\n\n[{}: {} bytes]",local(s,"Сохранён неполный фрагмент","Retained partial prefix"),value.bytes)); }
    text
}
fn blocks(s:&State, ui:&DiagnosticsUi, view:&DiagnosticView)->Vec<Block> {
    let mut result=Vec::new();
    let mut add=|title:String,text:String|result.push(Block{title,text});
    match ui.section {
        Section::Prompt => {
            add(local(s,"Контекст","Context"),json(&view.context));
            add(local(s,"Ввод","Input"),bounded(s,&view.input,false));
            if let Some(prompt)=&view.prompt {
                if let Some(system)=&prompt.system_instruction { add("system".into(),bounded(s,system,false)); }
                for message in &prompt.messages {
                    let tokens=view.usage.estimated.per_message.iter().find(|p|p.index==message.index+usize::from(prompt.system_instruction.is_some()) && p.role==message.role);
                    let suffix=tokens.map(|p|format!(" · ~{} tok",p.estimated_tokens)).unwrap_or_default();
                    add(format!("{} · {}{}",message.index+1,message.role,suffix),bounded(s,&message.text,false));
                }
                if prompt.messages_truncated { add(local(s,"Ограничение","Retention limit"),local(s,"Часть сообщений не сохранена.","Some messages were not retained.")); }
            }
        }
        Section::Request => if let Some(request)=&view.provider_request {
            add(local(s,"Провайдер и модель","Provider and model"),format!("{} · {} · {}\n{}\n{}\nTemperature: {:?}\nMax output tokens: {:?}",request.provider,request.protocol,request.dialect,request.model.text,request.endpoint.text,request.temperature,request.max_output_tokens));
            add(local(s,"Тело запроса","Request body"),bounded(s,&request.body,ui.format));
        },
        Section::Response => {
            if let Some(response)=&view.provider_response {
                add(local(s,"Статус","Status"),format!("HTTP: {:?}\n{} ms\nComplete: {}\nFinish reason: {}",response.status,response.elapsed_ms,response.complete,response.finish_reason.as_ref().map(|v|v.text.as_str()).unwrap_or("—")));
                add(local(s,"Тело ответа","Response body"),bounded(s,&response.raw_body,ui.format));
            }
            if let Some(error)=&view.provider_error {add(local(s,"Ошибка провайдера","Provider error"),bounded(s,error,false));}
            if let Some(outcome)=&view.outcome {add(local(s,"Результат","Outcome"),json(outcome));}
        }
        Section::Usage => {
            let actual=view.usage.actual.as_ref();
            add(local(s,"Фактические токены","Reported tokens"),actual.map(json).unwrap_or_else(||local(s,"Провайдер не сообщил расход токенов.","Provider did not report token usage.")));
            add(local(s,"Оценка","Estimate"),json(&view.usage.estimated));
        }
        Section::Lifecycle => {
            add(local(s,"Запрос","Request"),json(&view.request));
            add(local(s,"Переходы","Transitions"),json(&view.transitions));
            add(local(s,"Время","Timing"),json(&view.timing));
            add(local(s,"Отсутствующие данные","Missing artifacts"),json(&view.missing));
            add(local(s,"Удаление секретов","Redaction"),json(&view.redaction));
        }
        Section::All => add("JSON".into(),json(view)),
    }
    result
}
fn search_pattern(query:&str)->Option<regex::Regex> {
    let query=query.trim();
    if query.is_empty(){return None;}
    regex::RegexBuilder::new(&regex::escape(query)).case_insensitive(true).build().ok()
}
fn matching(blocks:&[Block], query:&str)->Vec<usize> {
    let pattern=search_pattern(query);
    blocks.iter().enumerate().filter(|(_,b)|query.trim().is_empty() || pattern.as_ref().is_some_and(|p|p.is_match(&b.title)||p.is_match(&b.text))).map(|(i,_)|i).collect()
}
fn highlighted(value:&str,query:&str)->El {
    let spans=search_pattern(query).into_iter().flat_map(|p|p.find_iter(value).take(1024).map(|m|rune::Span::new(m.start(),m.end()).bg(c(ACCENT_SOFT),1.0).color(c(SETTINGS_WARNING))).collect::<Vec<_>>()).collect();
    rune::rich(value,spans).font(TextStyle::new(12.0,400.0)).color(c(TEXT)).wrap_anywhere().selectable(true)
}
fn tab(s:&State, ui:&DiagnosticsUi, binding:DiagnosticBinding, section:Section, key:&str, ru:&str, en:&str)->El {
    sk::button(&format!("diagnostic-tab-{key}"),local(s,ru,en),None,ui.section==section, |visual| visual.grow(1.0).min_w(0.0))
        .on_press(move|s:&mut State|if let Some(ui)=DiagnosticsUi::at(s,binding) { ui.select_section(section); }).build()
}
fn summary(s:&State,v:&DiagnosticView,binding:DiagnosticBinding)->El {
    let exact = v.usage.actual.as_ref();
    let estimate = &v.usage.estimated;
    let input = exact.and_then(|usage| usage.input_tokens).map(|count| count.to_string())
        .unwrap_or_else(|| if estimate.method.is_empty() { "—".into() } else { format!("~{}", estimate.input_tokens) });
    let output = exact.and_then(|usage| usage.output_tokens).map(|count| count.to_string())
        .unwrap_or_else(|| if estimate.method.is_empty() { "—".into() } else { format!("~{}", estimate.output_tokens) });
    row().w_full().items_center().gap(12.0)
        .child(label(format!("{} · {} ms",if v.complete{local(s,"Завершён","Complete")}else{local(s,"В процессе","In progress")},v.timing.elapsed_ms),12.0,600.0,TEXT))
        .child(label(format!("{}: {input} · {}: {output}",local(s,"Входные токены","Input tokens"),local(s,"Выходные токены","Output tokens")),12.0,500.0,MUTED).grow(1.0).truncate())
        .child(sk::button("diagnostic-copy-all",local(s,"JSON целиком","Copy all JSON"),None,false, std::convert::identity).on_press(move|s:&mut State,tx: &mut rune::Tx|if let Some(v)=DiagnosticsUi::at(s,binding).and_then(|ui|ui.view.as_deref()){tx.copy(json(v));}).build())
}
fn viewer(s:&State,ui:&DiagnosticsUi,v:&DiagnosticView,binding:DiagnosticBinding)->El {
    let blocks=blocks(s,ui,v);
    let matches=matching(&blocks,&ui.search.text);
    let position=ui.selected.min(matches.len().saturating_sub(1));
    let current=matches.get(position).and_then(|&i|blocks.get(i));
    let count=matches.len();
    let navigation=row().w_full().items_center().gap(6.0)
        .child(text_input(&ui.search,TextStyle::new(13.0,450.0)).key("diagnostic-search").label(local(s,"Поиск по разделу","Search section")).single_line().h(36.0).padding(8.0).grow(1.0).min_w(0.0).radius(8.0).fill(c(SETTINGS_FIELD)).color(c(TEXT)).placeholder(local(s,"Поиск по разделу","Search section"),c(MUTED))
            .on_edit_opt(rune::edit_access_opt(move|s:&mut State|DiagnosticsUi::at(s,binding).map(|ui|&mut ui.search))).on_input_change(move|s:&mut State,_|if let Some(ui)=DiagnosticsUi::at(s,binding){ui.selected=0;ui.changed();}))
        .child(sk::button_enabled("diagnostic-prev","‹".into(),None,false,count>1, std::convert::identity).on_press(move|s:&mut State|if count>1 && let Some(ui)=DiagnosticsUi::at(s,binding){ui.select((position+count-1)%count); }).build())
        .child(label(format!("{}/{}",if count==0{0}else{position+1},count),12.0,500.0,MUTED))
        .child(sk::button_enabled("diagnostic-next","›".into(),None,false,count>1, std::convert::identity).on_press(move|s:&mut State|if count>1 && let Some(ui)=DiagnosticsUi::at(s,binding){ui.select((position+1)%count); }).build())
        .children(matches!(ui.section,Section::Request|Section::Response).then(||sk::button("diagnostic-format",local(s,"Формат JSON","Format JSON"),None,ui.format, std::convert::identity).on_press(move|s:&mut State|if let Some(ui)=DiagnosticsUi::at(s,binding){ui.format=!ui.format;ui.selected=0;ui.changed();}).build()));
    let list=col().key("diagnostic-block-list").w(215.0).shrink().min_h(0.0).gap(4.0).scroll(ScrollSpec::default())
        .children(matches.iter().enumerate().map(|(i,&index)| {
            sk::button(&format!("diagnostic-block-{i}"),blocks[index].title.clone(),None,i==position, |visual| visual.w_full().justify_start()).on_press(move|s:&mut State|if let Some(ui)=DiagnosticsUi::at(s,binding){ui.select(i);}).build()
        }));
    let body=if let Some(block)=current {
        let copy=block.text.clone();
        col().grow(1.0).min_w(0.0).min_h(0.0).gap(6.0)
            .child(row().w_full().items_center().gap(8.0).child(label(&block.title,13.0,600.0,TEXT).grow(1.0).truncate()).child(sk::button("diagnostic-copy-block",local(s,"Копировать","Copy"),None,false, std::convert::identity).on_press(move|s:&mut State,tx: &mut rune::Tx|if DiagnosticsUi::at(s,binding).is_some(){tx.copy(copy.clone());}).build()))
            .child(col().key(format!("diagnostic-text-{position}")).w_full().grow(1.0).min_h(0.0).padding(10.0).radius(8.0).fill(c(SETTINGS_FIELD)).scroll(ScrollSpec::default())
                .child(highlighted(&block.text,&ui.search.text)))
    } else {col().grow(1.0).min_w(0.0).child(sk::hint(local(s,"Нет данных или совпадений.","No data or matches.")))};
    col().w_full().gap(8.0).shrink().min_h(0.0)
        .child(summary(s,v,binding))
        .child(row().w_full().gap(4.0)
            .child(tab(s,ui,binding,Section::Prompt,"prompt","Контекст","Context"))
            .child(tab(s,ui,binding,Section::Request,"request","Запрос","Request"))
            .child(tab(s,ui,binding,Section::Response,"response","Ответ","Response"))
            .child(tab(s,ui,binding,Section::Usage,"usage","Токены","Usage"))
            .child(tab(s,ui,binding,Section::Lifecycle,"lifecycle","События","Lifecycle"))
            .child(tab(s,ui,binding,Section::All,"all","JSON","JSON")))
        .child(navigation)
        .child(row().w_full().h(350.0).shrink().min_h(0.0).gap(10.0).child(list).child(body))
}
pub(super) fn overlay(s:&State,layer:&mut Vec<El>) {
    let ui=&s.sandbox_ui.diagnostics;
    let Some(binding)=ui.binding(s) else {return;};
    let body=if let Some(v)=&ui.view{viewer(s,ui,v,binding)}else{sk::hint(if ui.ready(){local(s,"Трасса этого запроса отсутствует в текущем запуске.","This request trace is unavailable in the current run.")}else{local(s,"Чтение диагностики…","Reading diagnostics…")})};
    Dialog::new("sandbox-diagnostics",local(s,"Контекст запроса","Request context")).open(true).fit().width(920.0)
        .on_close(move|s:&mut State|DiagnosticsUi::close(s,binding)).child(col().w_full().padding(12.0).shrink().min_h(0.0).child(body)).build(&sk::form_kit(),layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostic_publication_retires_content_and_close_from_previous_session() {
        let mut state = State::fixture();
        state.navigate(crate::desktop::state::Page::Sandbox);
        let first = Uuid::new_v4();
        state.sandbox_ui.diagnostics.begin(first);
        let loading = state.sandbox_ui.diagnostics.binding(&state).unwrap();
        assert!(state.sandbox_ui.diagnostics.observe(first, None));
        assert!(DiagnosticsUi::at(&mut state, loading).is_none());
        let ready = state.sandbox_ui.diagnostics.binding(&state).unwrap();
        DiagnosticsUi::at(&mut state, ready).unwrap().select_section(Section::Response);
        assert!(DiagnosticsUi::at(&mut state, ready).is_none());
        let current = state.sandbox_ui.diagnostics.binding(&state).unwrap();
        DiagnosticsUi::close(&mut state, current);
        let second = Uuid::new_v4();
        state.sandbox_ui.diagnostics.begin(second);
        DiagnosticsUi::close(&mut state, current);
        assert!(state.sandbox_ui.diagnostics.open);
        assert!(DiagnosticsUi::at(&mut state, current).is_none());
        assert!(!state.sandbox_ui.diagnostics.observe(first, None));
        assert!(state.sandbox_ui.diagnostics.observe(second, None));
    }

    #[test]
    fn diagnostic_search_and_late_result_fence() {
        let blocks=vec![Block{title:"system".into(),text:"Привет".into()},Block{title:"user".into(),text:"ПРИВЕТ ещё".into()}];
        assert_eq!(matching(&blocks,"привет"),vec![0,1]);
        assert_eq!(matching(&blocks,"USER"),vec![1]);
        assert!(matching(&blocks,"missing").is_empty());
        let text="é ПРИВЕТ привет";
        let pattern=search_pattern("привет").unwrap();
        assert_eq!(pattern.find_iter(text).map(|m|m.as_str()).collect::<Vec<_>>(),vec!["ПРИВЕТ","привет"]);
        let first=Uuid::new_v4();let second=Uuid::new_v4();let mut ui=DiagnosticsUi::default();
        ui.begin(first);ui.begin(second);
        assert!(!ui.observe(first,None));assert!(!ui.ready());
        assert!(ui.observe(second,None));assert!(ui.ready());
        assert!(!ui.observe(second,None));
        ui=Default::default();assert!(!ui.observe(second,None));assert!(!ui.open);
    }
}
