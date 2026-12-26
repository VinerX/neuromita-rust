use super::*;
use neuromita::{
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    game_link::GameLinkConfig,
    generation::{
        GenerationInput, GenerationPreset, GenerationProvider, ProviderFuture, ProviderKind,
        ProviderTemplate, ResponseGenerator, StructuredResponse,
        gemini::{GeminiTemplate, GenerationSettings},
    },
    request::{CancelReason, RequestOutcome},
    settings::{SettingsApi, SpeechSettings, VoiceSettings},
    voice::{VoiceError, VoiceFuture, VoiceOptions, VoiceProvider},
};
use serde_json::{Value, json};
use std::{num::NonZeroUsize, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::Notify,
    time::timeout,
};

const ANSWER: &str = "Ответ до окончания озвучки.";

struct Model;

impl GenerationProvider for Model {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }

    fn generate(&self, _: GenerationInput, _: ProviderTemplate) -> ProviderFuture<'_> {
        Box::pin(async { Ok(StructuredResponse::spoken(ANSWER)) })
    }
}

#[derive(Default)]
struct DelayedVoice {
    started: Notify,
    release: Notify,
}

impl VoiceProvider for DelayedVoice {
    fn synthesize(&self, text: Arc<str>, options: VoiceOptions) -> VoiceFuture<'_> {
        Box::pin(async move {
            assert_eq!(options.character, Some(CharacterId::Kind));
            assert_eq!(&*text, ANSWER);
            self.started.notify_one();
            self.release.notified().await;
            Err(VoiceError::Unavailable)
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_reply_visible_in_rune_while_synthesis_is_blocked() {
    check_unity_reply(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_late_voice_cancel_keeps_one_accepted_reply_without_audio() {
    check_unity_reply(true).await;
}

fn visible_answers(rt: &Runtime<State>) -> usize {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.text.as_deref() == Some(ANSWER))
        .count()
}

async fn check_unity_reply(cancel_voice: bool) {
    let _serial = crate::CORE_TEST_MUTEX.lock().await;
    let limit = NonZeroUsize::new(8).unwrap();
    let deadline = Duration::from_secs(10);
    let voice = Arc::new(DelayedVoice::default());
    let mut config = ApplicationConfig::minimal(
        GenerationPreset::new(ProviderTemplate::Gemini(
            GeminiTemplate::google(
                "test-model",
                "test-key",
                GenerationSettings::new(0.0, 128, deadline).unwrap(),
            )
            .unwrap(),
        )),
        ResponseGenerator::new([Arc::new(Model) as Arc<dyn GenerationProvider>]).unwrap(),
        RuntimeLimits {
            request_queue: limit,
            discovery_buffer: limit,
            character_commands: limit,
            presenter_updates: limit,
            retained_finished: limit,
        },
        "127.0.0.1:0".parse().unwrap(),
    );
    config.voice = voice.clone();
    config.game_link = Some(GameLinkConfig::new("127.0.0.1:0".parse().unwrap()));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    SettingsApi::edit::<SpeechSettings>(|s| s.tts.enabled = true).unwrap();
    SettingsApi::edit::<VoiceSettings>(|s| s.in_game = true).unwrap();
    let api = app.presenter();
    let scope = api.selection.scope();
    assert_ne!(scope.selection.character, CharacterId::Kind);
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(scope.selection);
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1120.0, 680.0),
        Env::new(true, 1.0),
    );
    rt.add_font(
        include_bytes!("../../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
    );
    let initial = api.conversation.snapshot_scope(scope, None).await.unwrap();
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, Box::new(initial)), tx));
    rt.update(|s, _| s.sandbox_ui.set_all_mitas_history(true));
    frame(&mut rt);
    let mut requests = api.conversation.observe_requests();
    let (read, mut write) = TcpStream::connect(app.game_link().unwrap().address())
        .await
        .unwrap()
        .into_split();
    let mut lines = BufReader::new(read).lines();
    let task = json!({
        "action":"create_task","req_id":uuid::Uuid::new_v4(),"type":"answer",
        "character":"Kind","sender":"Player","participants":["Kind"],
        "data":{"message":"Ты меня слышишь?"},"context":{}
    });
    write
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    timeout(deadline, voice.started.notified()).await.unwrap();
    let pending = timeout(deadline, async {
        requests
            .wait_for(|model| {
                model.requests.iter().any(|r| {
                    matches!(r.metadata.source, RequestSource::Game(_))
                        && matches!(
                            r.snapshot.state,
                            RequestState::Processing(ProcessingStage::GeneratingVoice { .. })
                        )
                })
            })
            .await
            .unwrap();
        api.conversation.snapshot_scope(scope, None).await.unwrap()
    })
    .await
    .expect("Rune must receive the request without waiting for TTS");
    let row = pending
        .requests
        .requests
        .iter()
        .find(|r| matches!(r.metadata.source, RequestSource::Game(_)))
        .unwrap();
    let id = row.metadata.id;
    assert!(row.snapshot.can_cancel());
    let RequestState::Processing(ProcessingStage::GeneratingVoice { text, event_id }) =
        &row.snapshot.state
    else {
        panic!("expected blocked synthesis");
    };
    assert_eq!(text.as_ref(), ANSWER);
    let event_id = *event_id;
    assert!(pending.messages.iter().any(|m| {
        m.event_id == event_id && m.role == MessageRole::Assistant && m.content == ANSWER
    }));

    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, Box::new(pending)), tx));
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(rt.presented(&pending_text_key(id)).is_none());
    assert_eq!(visible_answers(&rt), 1);

    let expected_status = if cancel_voice {
        api.conversation.cancel(id).unwrap();
        "SUCCESS"
    } else {
        voice.release.notify_one();
        "FAILED_ON_VOICEOVER"
    };
    timeout(deadline, async {
        while let Some(line) = lines.next_line().await.unwrap() {
            let frame: Value = serde_json::from_str(&line).unwrap();
            if frame["type"] == "task_update" && frame["status"] != "PENDING" {
                assert_eq!(frame["status"], expected_status);
                assert_eq!(frame["body"]["result"]["response"], ANSWER);
                return;
            }
        }
        panic!("missing final Unity response");
    })
    .await
    .unwrap();
    timeout(
        deadline,
        requests.wait_for(|model| {
            model
                .requests
                .iter()
                .any(|r| r.metadata.id == id && r.snapshot.is_resolved())
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let done = api.conversation.snapshot_scope(scope, None).await.unwrap();
    if cancel_voice {
        let row = done
            .requests
            .requests
            .iter()
            .find(|r| r.metadata.id == id)
            .unwrap();
        assert!(matches!(
            &row.snapshot.state,
            RequestState::Finished(RequestOutcome::Success(response))
                if response.event_id == event_id && response.audio.is_none()
        ));
    }
    assert_eq!(
        done.messages.iter().filter(|m| m.content == ANSWER).count(),
        1
    );
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, Box::new(done)), tx));
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(rt.presented(&pending_text_key(id)).is_none());
    assert_eq!(visible_answers(&rt), 1);
    app.shutdown().await.unwrap();
}

#[test]
fn unity_preview_respects_history_filter_and_cancellation() {
    let (mut rt, origin, _) = stream_runtime((1120.0, 680.0), 1.0, 0);
    let mut game = request(
        4,
        CharacterId::Kind,
        TurnIntent::Initiate,
        RequestState::Processing(ProcessingStage::TextReady {
            text: ANSWER.into(),
        }),
    );
    game.metadata.source = RequestSource::Game(uuid::Uuid::new_v4());
    Arc::make_mut(&mut game.snapshot).metadata = game.metadata.clone();
    let other = request(
        5,
        CharacterId::Crazy,
        TurnIntent::Initiate,
        RequestState::Processing(ProcessingStage::GeneratingVoice {
            text: "private".into(),
            event_id: EventId::new(),
        }),
    );
    let id = game.metadata.id;
    let mut generating = game.clone();
    let draft = Arc::make_mut(&mut generating.snapshot);
    draft.state = RequestState::Processing(ProcessingStage::GeneratingText);
    draft.streamed_text = Some("draft".into());
    let mut next = snapshot(2, 0, vec![generating.clone(), other.clone()], vec![]);
    next.read_only = true;
    next.hardcore = true;
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
    frame(&mut rt);
    assert!(text(&rt, &pending_text_key(id)).is_none());
    let draft = Arc::make_mut(&mut generating.snapshot);
    draft.revision += 1;
    draft.streamed_text = Some("another draft".into());
    let next = request_tick(
        rt.state.chat.conversation().snapshot().unwrap(),
        3,
        vec![generating, other.clone()],
    );
    rt.update_if(|s, tx| {
        assert!(!s.apply_rendered(Update::Snapshot(origin, next), tx));
        false
    });
    Arc::make_mut(&mut game.snapshot).revision = 3;
    let next = request_tick(
        rt.state.chat.conversation().snapshot().unwrap(),
        4,
        vec![game.clone(), other.clone()],
    );
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
    frame(&mut rt);
    assert_eq!(text(&rt, &pending_text_key(id)).as_deref(), Some(ANSWER));
    rt.update(|s, _| s.sandbox_ui.set_all_mitas_history(false));
    frame(&mut rt);
    assert!(text(&rt, &pending_text_key(id)).is_none());
    rt.update(|s, _| s.sandbox_ui.set_all_mitas_history(true));
    frame(&mut rt);
    assert_eq!(text(&rt, &pending_text_key(id)).as_deref(), Some(ANSWER));
    let cancelled = Arc::make_mut(&mut game.snapshot);
    cancelled.revision += 1;
    cancelled.state = RequestState::Cancelled;
    let next = request_tick(
        rt.state.chat.conversation().snapshot().unwrap(),
        5,
        vec![game, other],
    );
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
    frame(&mut rt);
    assert!(text(&rt, &pending_text_key(id)).is_none());
}

fn voice_preview(id: u128, character: CharacterId, answer: &str, event_id: EventId) -> RequestView {
    let mut view = request(
        id,
        character,
        TurnIntent::Initiate,
        RequestState::Processing(ProcessingStage::GeneratingVoice {
            text: answer.into(),
            event_id,
        }),
    );
    view.metadata.source = RequestSource::Game(uuid::Uuid::new_v4());
    Arc::make_mut(&mut view.snapshot).metadata = view.metadata.clone();
    view
}

#[test]
fn unity_voice_preview_waits_for_its_event_even_during_late_cancel() {
    let mut ui = ConversationUi::default();
    let mut reply = message(2, MessageRole::Assistant);
    reply.content = ANSWER.into();
    let mut prior = message(1, MessageRole::Assistant);
    prior.content = ANSWER.into();
    let mut turn = voice_preview(7, CharacterId::Crazy, ANSWER, reply.event_id);
    let id = turn.metadata.id;
    let pending = Arc::make_mut(&mut turn.snapshot);
    pending.cancel_reason = Some(CancelReason::User);
    ui.observe(snapshot(1, 1, vec![turn.clone()], vec![prior.clone()]));
    assert_eq!(ui.streaming_content(), Some((id, ANSWER)));
    assert_eq!(
        ui.game_requests(true).next().unwrap().game_text(),
        Some(ANSWER)
    );

    ui.observe(snapshot(2, 2, vec![turn], vec![prior, reply]));
    assert!(ui.streaming_content().is_none());
    assert!(ui.game_requests(true).next().is_none());
    assert!(ui.request_visual().unwrap().phase == RequestPhase::Voice);
}

#[test]
fn unity_parallel_previews_accept_either_kind_first() {
    for first in [0_usize, 1] {
        let (mut rt, origin, _) = stream_runtime((1120.0, 680.0), 1.0, 0);
        let events = [EventId::new(), EventId::new()];
        let turns = [
            voice_preview(10, CharacterId::Kind, ANSWER, events[0]),
            voice_preview(10 + (1 << 32), CharacterId::Kind, ANSWER, events[1]),
        ];
        let ids = turns.each_ref().map(|r| r.metadata.id);
        let keys = ids.map(pending_text_key);
        // Neither the identical content nor the arrival order identifies the reply.
        let history = [first, 1 - first].map(|index| {
            let mut reply = message(if index == first { 1 } else { 2 }, MessageRole::Assistant);
            reply.event_id = events[index];
            reply.content = ANSWER.into();
            reply
        });
        for step in 0..=2 {
            let mut next = snapshot(
                2 + step as u64,
                step as u64,
                turns.to_vec(),
                history[..step].to_vec(),
            );
            next.read_only = true;
            next.hardcore = true;
            rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
            frame(&mut rt);
            rt.settle_all();
            frame(&mut rt);
            for (i, key) in keys.iter().enumerate() {
                let pending = step == 0 || (step == 1 && i != first);
                assert_eq!(text(&rt, key).as_deref(), pending.then_some(ANSWER));
            }
            assert_eq!(visible_answers(&rt), 2);
            if step == 0 {
                let names =
                    ids.map(|id| text(&rt, &format!("game-pending-name-{}", id.0)).unwrap());
                assert_ne!(names[0], names[1]);
            }
        }
    }
}

#[test]
fn unity_parallel_previews_filter_and_cancel_independently() {
    let (mut rt, origin, _) = stream_runtime((1120.0, 680.0), 1.0, 0);
    let mut kind = voice_preview(7, CharacterId::Kind, "Kind reply", EventId::new());
    let mut crazy = voice_preview(8, CharacterId::Crazy, "Follow-up", EventId::new());
    crazy.metadata.source = RequestSource::GameFollowUp;
    Arc::make_mut(&mut crazy.snapshot).metadata = crazy.metadata.clone();
    let a = pending_text_key(kind.metadata.id);
    let b = pending_text_key(crazy.metadata.id);
    let mut next = snapshot(2, 0, vec![kind.clone(), crazy.clone()], vec![]);
    next.read_only = true;
    next.hardcore = true;
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
    for all in [true, false, true] {
        rt.update(|s, _| s.sandbox_ui.set_all_mitas_history(all));
        frame(&mut rt);
        assert_eq!(text(&rt, &a).as_deref(), all.then_some("Kind reply"));
        assert_eq!(text(&rt, &b).as_deref(), Some("Follow-up"));
    }
    let cancelled = Arc::make_mut(&mut kind.snapshot);
    cancelled.revision += 1;
    cancelled.state = RequestState::Cancelled;
    let next = request_tick(
        rt.state.chat.conversation().snapshot().unwrap(),
        3,
        vec![kind, crazy],
    );
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
    frame(&mut rt);
    assert!(text(&rt, &a).is_none());
    assert_eq!(text(&rt, &b).as_deref(), Some("Follow-up"));
}
