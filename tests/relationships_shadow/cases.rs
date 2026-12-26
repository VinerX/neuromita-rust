use super::*;
use model::{
    Change, CurrentRelationshipState::Tension, Disposition::Trust, Experience, Uncertainty,
};
use neuromita::character::{
    CharacterId::{Crazy, Kind},
    CharacterState,
};

const PLAYER: SubjectId = SubjectId::Player;

fn head(shadow: &Shadow, branch: BranchId) -> u64 {
    shadow.store.branch(branch).unwrap().head_sequence
}

fn fixture(
    shadow: &mut Shadow,
    kind: EventKind,
    observers: &[ActorKey],
    payload: Value,
) -> EventId {
    let mut draft = EventDraft::new(kind);

    draft.payload = payload.as_object().unwrap().clone();
    if matches!(
        kind,
        EventKind::CharacterKnowledgeForgotten | EventKind::CharacterKnowledgeRevealed
    ) {
        draft.kind = EventKind::SessionNote;
        draft
            .payload
            .insert("shadow_knowledge_control".into(), json!(kind));
    }
    shadow.address(&mut draft, observers).unwrap();
    let id = draft.id;
    let branch = shadow.root;
    let at = head(shadow, branch);
    shadow
        .store
        .append(branch, at, &id.0.to_string(), json!({}), vec![draft])
        .unwrap();
    id
}

fn cause(shadow: &mut Shadow, observers: &[ActorKey]) -> EventId {
    fixture(
        shadow,
        EventKind::SessionNote,
        observers,
        json!({"content":"A shared promise"}),
    )
}

fn proposal(
    branch: BranchId,
    owner: ActorKey,
    subject: SubjectId,
    cause: EventId,
    changes: Vec<Change>,
) -> Proposal {
    Proposal {
        branch,
        id: EventId::new(),
        owner,
        text: "I remember.".into(),
        effects: changes
            .into_iter()
            .map(|change| RelationshipEffect {
                subject,
                cause,
                change,
            })
            .collect(),
    }
}

fn accept(shadow: &mut Shadow, branch: BranchId, reply: &Proposal) {
    shadow
        .decide(branch, head(shadow, branch), reply, Decision::Accept)
        .unwrap();
}

#[test]
fn directed_history_and_belief_never_become_reverse_facts() {
    let mut shadow = Shadow::new();
    let crazy = shadow.spawn(Crazy);
    let kind = shadow.spawn(Kind);
    let branch = shadow.root;
    let source = cause(&mut shadow, &[crazy, kind]);
    let first = proposal(
        branch,
        crazy,
        SubjectId::Character(kind),
        source,
        vec![
            Change::Experienced(Experience::Promise),
            Change::Disposition(Trust, "I trust this promise".into()),
            Change::Current(Tension, "still uneasy".into()),
            Change::Belief {
                claim: "Kind trusts me".into(),
                uncertainty: Uncertainty::Possible,
            },
        ],
    );
    accept(&mut shadow, branch, &first);
    fixture(
        &mut shadow,
        EventKind::CharacterKnowledgeRevealed,
        &[kind],
        json!({"event_ids":[first.id]}),
    );
    assert!(
        shadow
            .context(branch, None, kind)
            .unwrap()
            .relationship(SubjectId::Character(crazy))
            .is_none()
    );
    accept(
        &mut shadow,
        branch,
        &proposal(
            branch,
            kind,
            SubjectId::Character(crazy),
            source,
            vec![Change::Disposition(Trust, "undecided".into())],
        ),
    );
    let context = shadow.context(branch, None, crazy).unwrap();
    assert_eq!(context.owner(), crazy);
    assert!(context.relationship(PLAYER).is_none());
    let relation = context.relationship(SubjectId::Character(kind)).unwrap();
    assert_eq!(relation.disposition[&Trust], "I trust this promise");
    assert_eq!(relation.current[&Tension], "still uneasy");
    assert_eq!(relation.history.len(), 4);
    assert_eq!(relation.history[0].reply, first.id);
    assert_eq!(
        relation.beliefs().collect::<Vec<_>>(),
        [(source, "Kind trusts me", Uncertainty::Possible)]
    );
    let reverse = shadow.context(branch, None, kind).unwrap();
    assert_eq!(
        reverse
            .relationship(SubjectId::Character(crazy))
            .unwrap()
            .disposition[&Trust],
        "undecided"
    );
}

#[test]
fn atomic_cancel_invalid_batch_and_stale_prefix_leave_no_reply() {
    let mut shadow = Shadow::new();
    let crazy = shadow.spawn(Crazy);
    let kind = shadow.spawn(Kind);
    let branch = shadow.root;
    let source = cause(&mut shadow, &[crazy]);
    let hidden = cause(&mut shadow, &[kind]);
    let at = head(&shadow, branch);
    let valid = proposal(
        branch,
        crazy,
        PLAYER,
        source,
        vec![Change::Experienced(Experience::Promise)],
    );
    shadow.decide(branch, at, &valid, Decision::Cancel).unwrap();
    for invalid in [
        RelationshipEffect {
            cause: hidden,
            ..valid.effects[0].clone()
        },
        RelationshipEffect {
            subject: SubjectId::Character(crazy),
            ..valid.effects[0].clone()
        },
        RelationshipEffect {
            change: Change::Current(Tension, "  ".into()),
            ..valid.effects[0].clone()
        },
    ] {
        let mut batch = valid.clone();
        batch.effects.push(invalid);
        assert!(matches!(
            shadow.decide(branch, at, &batch, Decision::Accept),
            Err(TimelineError::Invalid(_))
        ));
    }
    assert_eq!(
        shadow.decide(branch, at - 1, &valid, Decision::Accept),
        Err(TimelineError::ConcurrentWrite)
    );
    assert_eq!(head(&shadow, branch), at);
    assert!(
        shadow
            .context(branch, None, crazy)
            .unwrap()
            .relationship(PLAYER)
            .is_none()
    );
}

#[test]
fn atomic_retry_is_idempotent_but_changed_payload_conflicts() {
    let mut shadow = Shadow::new();
    let crazy = shadow.spawn(Crazy);
    let branch = shadow.root;
    let source = cause(&mut shadow, &[crazy]);
    let at = head(&shadow, branch);
    let mut reply = proposal(
        branch,
        crazy,
        PLAYER,
        source,
        vec![Change::Experienced(Experience::Reconciliation)],
    );
    for _ in 0..2 {
        shadow.decide(branch, at, &reply, Decision::Accept).unwrap();
    }
    reply.effects[0].change = Change::Experienced(Experience::Conflict);
    assert_eq!(
        shadow.decide(branch, at, &reply, Decision::Accept),
        Err(TimelineError::Conflict)
    );
    assert_eq!(head(&shadow, branch), at + 1);
    let context = shadow.context(branch, None, crazy).unwrap();
    assert_eq!(context.relationship(PLAYER).unwrap().history.len(), 1);
    assert_eq!(
        shadow.store.event(branch, reply.id).unwrap().draft.payload["content"],
        reply.text
    );
}

#[test]
fn visibility_forget_then_reveal_replays_in_acceptance_order() {
    let mut shadow = Shadow::new();
    let crazy = shadow.spawn(Crazy);
    let branch = shadow.root;
    let first = cause(&mut shadow, &[crazy]);
    let second = cause(&mut shadow, &[crazy]);
    let old = proposal(
        branch,
        crazy,
        PLAYER,
        first,
        vec![Change::Current(Tension, "high".into())],
    );
    accept(&mut shadow, branch, &old);
    accept(
        &mut shadow,
        branch,
        &proposal(
            branch,
            crazy,
            PLAYER,
            second,
            vec![Change::Current(Tension, "resolved".into())],
        ),
    );
    let before = shadow.context(branch, None, crazy).unwrap();
    for target in [first, old.id] {
        fixture(
            &mut shadow,
            EventKind::CharacterKnowledgeForgotten,
            &[crazy],
            json!({"event_ids":[target]}),
        );
        let filtered = shadow.context(branch, None, crazy).unwrap();
        assert_eq!(filtered.relationship(PLAYER).unwrap().history.len(), 1);
        fixture(
            &mut shadow,
            EventKind::CharacterKnowledgeRevealed,
            &[crazy],
            json!({"event_ids":[target]}),
        );
        assert_eq!(shadow.context(branch, None, crazy).unwrap(), before);
    }
    assert_eq!(
        before.relationship(PLAYER).unwrap().current[&Tension],
        "resolved"
    );
}

#[test]
fn visibility_prefix_fork_and_reset_are_independent() {
    let mut shadow = Shadow::new();
    let crazy = shadow.spawn(Crazy);
    let kind = shadow.spawn(Kind);
    let branch = shadow.root;
    let source = cause(&mut shadow, &[crazy, kind]);
    let before = head(&shadow, branch);
    accept(
        &mut shadow,
        branch,
        &proposal(
            branch,
            crazy,
            PLAYER,
            source,
            vec![Change::Disposition(Trust, "open".into())],
        ),
    );
    let checkpoint = fixture(
        &mut shadow,
        EventKind::Checkpoint,
        &[],
        json!({"snapshot":{}}),
    );
    let at = head(&shadow, branch);
    let child = BranchId::new();
    shadow.store.fork(branch, checkpoint, child).unwrap();
    accept(
        &mut shadow,
        branch,
        &proposal(
            branch,
            kind,
            PLAYER,
            source,
            vec![Change::Experienced(Experience::Conflict)],
        ),
    );
    accept(
        &mut shadow,
        child,
        &proposal(
            child,
            crazy,
            PLAYER,
            source,
            vec![Change::Disposition(Trust, "guarded".into())],
        ),
    );
    fixture(
        &mut shadow,
        EventKind::CharacterContextReset,
        &[crazy],
        json!({}),
    );
    assert!(
        shadow
            .context(branch, Some(before), crazy)
            .unwrap()
            .relationship(PLAYER)
            .is_none()
    );
    assert_eq!(
        shadow
            .context(branch, Some(at), crazy)
            .unwrap()
            .relationship(PLAYER)
            .unwrap()
            .disposition[&Trust],
        "open"
    );
    assert_eq!(
        shadow
            .context(child, None, crazy)
            .unwrap()
            .relationship(PLAYER)
            .unwrap()
            .disposition[&Trust],
        "guarded"
    );
    assert!(
        shadow
            .context(branch, None, crazy)
            .unwrap()
            .relationship(PLAYER)
            .is_none()
    );
    assert!(
        shadow
            .context(branch, None, kind)
            .unwrap()
            .relationship(PLAYER)
            .is_some()
    );
    assert!(
        shadow
            .context(child, None, kind)
            .unwrap()
            .relationship(PLAYER)
            .is_none()
    );
}

#[test]
fn migration_preserves_numeric_types_unknown_values_and_legacy_view() {
    let mut shadow = Shadow::new();
    let crazy = shadow.spawn(Crazy);
    let kind = shadow.spawn(Kind);
    let branch = shadow.root;
    let state = CharacterState {
        attitude: 52.75,
        ..CharacterState::default()
    };
    let vars = BTreeMap::from([
        ("Love".into(), json!(220)),
        ("Trust".into(), json!(0.125)),
        ("secret_trial".into(), Value::Null),
        ("custom".into(), json!({"tags":[true,"a"]})),
    ]);
    let original = vars.clone();
    let bindings = BTreeMap::from([
        ("Love".into(), PLAYER),
        ("Trust".into(), SubjectId::Character(kind)),
    ]);
    let id = EventId::new();
    for _ in 0..2 {
        let baseline = Baseline::migrate(crazy, &state, &vars, bindings.clone()).unwrap();
        shadow.import(id, &baseline).unwrap();
    }
    assert_eq!(head(&shadow, branch), 1);
    let unmapped = Baseline::migrate(kind, &state, &vars, BTreeMap::new()).unwrap();
    shadow.import(EventId::new(), &unmapped).unwrap();
    let other = shadow.context(branch, None, kind).unwrap();
    assert!(other.relationship(PLAYER).is_none());
    assert_eq!(other.legacy()["Love"], &json!(220));
    let source = cause(&mut shadow, &[crazy]);
    accept(
        &mut shadow,
        branch,
        &proposal(
            branch,
            crazy,
            PLAYER,
            source,
            vec![Change::Disposition(Trust, "fragile".into())],
        ),
    );
    let context = shadow.context(branch, None, crazy).unwrap();
    let player = context.relationship(PLAYER).unwrap();
    assert_eq!(
        player.legacy_metrics,
        BTreeMap::from([("Love".into(), json!(220))])
    );
    assert_eq!(
        context
            .relationship(SubjectId::Character(kind))
            .unwrap()
            .legacy_metrics["Trust"],
        json!(0.125)
    );
    assert!(
        context
            .relationship(SubjectId::Character(kind))
            .unwrap()
            .disposition
            .is_empty()
    );
    let legacy = context.legacy();
    assert_eq!(legacy.len(), vars.len() + 3);
    for (name, value) in &vars {
        assert_eq!(legacy[name.as_str()], value);
    }
    assert_eq!(legacy["attitude"], &json!(52.75));
    assert_eq!(legacy["boredom"], &json!(state.boredom));
    assert_eq!(legacy["stress"], &json!(state.stress));
    assert_eq!(vars, original);
    fixture(
        &mut shadow,
        EventKind::CharacterContextReset,
        &[crazy],
        json!({}),
    );
    assert!(
        shadow
            .context(branch, None, crazy)
            .unwrap()
            .legacy()
            .is_empty()
    );
    assert_eq!(
        shadow.context(branch, Some(1), crazy).unwrap().legacy()["Love"],
        &json!(220)
    );
}

#[test]
fn migration_rejects_ambiguous_bindings_and_conflicting_reimports() {
    let mut shadow = Shadow::new();
    let crazy = shadow.spawn(Crazy);
    let state = CharacterState::default();
    let vars = BTreeMap::from([("Love".into(), json!("unknown"))]);
    for (field, subject) in [
        ("stress", PLAYER),
        ("boredom", PLAYER),
        ("missing", PLAYER),
        ("Love", PLAYER),
        ("attitude", SubjectId::Character(crazy)),
    ] {
        assert!(
            Baseline::migrate(
                crazy,
                &state,
                &vars,
                BTreeMap::from([(field.into(), subject)])
            )
            .is_err()
        );
    }
    let collision = BTreeMap::from([("attitude".into(), json!(99))]);
    assert!(Baseline::migrate(crazy, &state, &collision, BTreeMap::new()).is_err());
    let id = EventId::new();
    let baseline = Baseline::migrate(
        crazy,
        &state,
        &vars,
        BTreeMap::from([("attitude".into(), PLAYER)]),
    )
    .unwrap();
    shadow.import(id, &baseline).unwrap();
    let changed = Baseline::migrate(crazy, &state, &vars, BTreeMap::new()).unwrap();
    assert_eq!(shadow.import(id, &changed), Err(TimelineError::Conflict));
    assert_eq!(
        shadow.import(EventId::new(), &changed),
        Err(TimelineError::Conflict)
    );
    let context = shadow.context(shadow.root, None, crazy).unwrap();
    assert_eq!(
        context.relationship(PLAYER).unwrap().legacy_metrics["attitude"],
        json!(state.attitude)
    );
    assert_eq!(context.legacy()["Love"], &json!("unknown"));
}

#[test]
fn roundtrip_preserves_personality_variables_counters_and_binding_without_replaying_history() {
    let mut shadow = Shadow::new();
    let branch = shadow.root;
    let owner = shadow.spawn(Crazy);
    let twin = shadow.spawn(Crazy);
    let state = CharacterState {
        revision: u64::MAX,
        accepted_replies: 17,
        attitude: 0.0,
        boredom: 100.0,
        stress: 0.125,
    };
    let vars = BTreeMap::from([
        ("Love".into(), json!(u64::MAX)),
        ("love".into(), json!("unchanged")),
        ("secretExposed".into(), json!(true)),
        ("current_fsm_state".into(), json!("Secret")),
        ("voice_profile".into(), json!({"tone":["soft",null]})),
    ]);
    let bindings = BTreeMap::from([
        ("Love".into(), SubjectId::Character(twin)),
        ("attitude".into(), PLAYER),
    ]);
    let id = EventId::new();
    let baseline = Baseline::migrate(owner, &state, &vars, bindings.clone()).unwrap();
    shadow.import(id, &baseline).unwrap();
    let original = shadow.context(branch, None, owner).unwrap();
    let source = cause(&mut shadow, &[owner]);
    accept(
        &mut shadow,
        branch,
        &proposal(
            branch,
            owner,
            PLAYER,
            source,
            vec![Change::Current(Tension, "angry".into())],
        ),
    );
    let snapshot = shadow.context(branch, None, owner).unwrap();
    let back = legacy::restore(&snapshot).unwrap();
    assert_eq!(back.owner, owner);
    assert_eq!(back.state, state);
    assert_eq!(back.variables, vars);
    assert_eq!(back.bindings, bindings);
    let again = Baseline::migrate(back.owner, &back.state, &back.variables, back.bindings).unwrap();
    shadow.import(id, &again).unwrap();
    assert_eq!(shadow.context(branch, None, owner).unwrap(), snapshot);
    assert_eq!(shadow.context(branch, Some(1), owner).unwrap(), original);
    fixture(
        &mut shadow,
        EventKind::CharacterContextReset,
        &[owner],
        json!({}),
    );
    assert!(legacy::restore(&shadow.context(branch, None, owner).unwrap()).is_none());
    assert_eq!(legacy::restore(&snapshot).unwrap().state, state);
}

#[test]
fn instances_same_template_separate_owners_targets_and_private_causes() {
    let mut shadow = Shadow::new();
    let branch = shadow.root;
    let a = shadow.spawn(Crazy);
    let b = shadow.spawn(Crazy);
    let witness = shadow.spawn(Kind);
    for (owner, n) in [(a, 11), (b, 92)] {
        let baseline = Baseline::migrate(
            owner,
            &CharacterState::default(),
            &BTreeMap::from([("Love".into(), json!(n))]),
            BTreeMap::from([("Love".into(), PLAYER)]),
        )
        .unwrap();
        shadow.import(EventId::new(), &baseline).unwrap();
    }
    let private = cause(&mut shadow, &[a]);
    let at = head(&shadow, branch);
    let invalid = proposal(
        branch,
        b,
        PLAYER,
        private,
        vec![Change::Experienced(Experience::Conflict)],
    );
    assert!(
        shadow
            .decide(branch, at, &invalid, Decision::Accept)
            .is_err()
    );
    assert_eq!(head(&shadow, branch), at);
    let shared = cause(&mut shadow, &[a, b, witness]);
    for (actor, target, description) in [
        (a, b, "my twin"),
        (b, a, "a stranger"),
        (witness, a, "first"),
        (witness, b, "second"),
    ] {
        let reply = proposal(
            branch,
            actor,
            SubjectId::Character(target),
            shared,
            vec![Change::Disposition(Trust, description.into())],
        );
        accept(&mut shadow, branch, &reply);
    }
    let read = |ctx: &RelationshipContext, target| {
        ctx.relationship(SubjectId::Character(target))
            .unwrap()
            .disposition[&Trust]
            .clone()
    };
    let first = shadow.context(branch, None, a).unwrap();
    let second = shadow.context(branch, None, b).unwrap();
    let third = shadow.context(branch, None, witness).unwrap();
    assert_eq!(first.legacy()["Love"], &json!(11));
    assert_eq!(second.legacy()["Love"], &json!(92));
    assert_eq!(read(&first, b), "my twin");
    assert_eq!(read(&second, a), "a stranger");
    assert_eq!(read(&third, a), "first");
    assert_eq!(read(&third, b), "second");
    fixture(
        &mut shadow,
        EventKind::CharacterKnowledgeForgotten,
        &[a],
        json!({"event_ids":[shared]}),
    );
    assert!(
        shadow
            .context(branch, None, a)
            .unwrap()
            .relationship(SubjectId::Character(b))
            .is_none()
    );
    assert_eq!(shadow.context(branch, None, b).unwrap(), second);
    fixture(
        &mut shadow,
        EventKind::CharacterContextReset,
        &[a],
        json!({}),
    );
    assert!(shadow.context(branch, None, a).unwrap().legacy().is_empty());
    assert_eq!(shadow.context(branch, None, b).unwrap(), second);
    assert_eq!(shadow.context(branch, None, witness).unwrap(), third);
}

#[test]
fn instances_reject_unknown_and_foreign_session_keys() {
    let mut shadow = Shadow::new();
    let branch = shadow.root;
    let owner = shadow.spawn(Crazy);
    let source = cause(&mut shadow, &[owner]);
    let at = head(&shadow, branch);
    for key in [
        ActorKey::new(SessionId::new(), owner.actor),
        ActorKey::new(owner.session, ActorId::new()),
    ] {
        assert!(shadow.context(branch, None, key).is_err());
        let target = SubjectId::Character(key);
        let invalid = proposal(
            branch,
            owner,
            target,
            source,
            vec![Change::Experienced(Experience::Promise)],
        );
        assert!(
            shadow
                .decide(branch, at, &invalid, Decision::Accept)
                .is_err()
        );
        assert_eq!(head(&shadow, branch), at);
    }
}

#[test]
fn branches_equal_heads_reject_cross_acceptance_and_keep_independent_history() {
    let mut shadow = Shadow::new();
    let owner = shadow.spawn(Crazy);
    let baseline = Baseline::migrate(
        owner,
        &CharacterState::default(),
        &BTreeMap::new(),
        BTreeMap::new(),
    )
    .unwrap();
    shadow.import(EventId::new(), &baseline).unwrap();
    let source = cause(&mut shadow, &[owner]);
    let checkpoint = fixture(
        &mut shadow,
        EventKind::Checkpoint,
        &[],
        json!({"snapshot":{}}),
    );
    let parent = shadow.root;
    let left = BranchId::new();
    let right = BranchId::new();
    for child in [left, right] {
        shadow.store.fork(parent, checkpoint, child).unwrap();
    }
    let at = head(&shadow, left);
    assert_eq!(at, head(&shadow, right));
    let reply = proposal(
        left,
        owner,
        PLAYER,
        source,
        vec![Change::Current(Tension, "left".into())],
    );
    assert_eq!(
        shadow.decide(right, at, &reply, Decision::Accept),
        Err(TimelineError::Conflict)
    );
    accept(&mut shadow, left, &reply);
    let wrong = proposal(
        right,
        owner,
        PLAYER,
        reply.id,
        vec![Change::Experienced(Experience::Conflict)],
    );
    assert!(shadow.decide(right, at, &wrong, Decision::Accept).is_err());
    accept(
        &mut shadow,
        right,
        &proposal(
            right,
            owner,
            PLAYER,
            source,
            vec![Change::Current(Tension, "right".into())],
        ),
    );
    for (branch, label) in [(left, "left"), (right, "right")] {
        let context = shadow.context(branch, None, owner).unwrap();
        assert_eq!(
            context.relationship(PLAYER).unwrap().current[&Tension],
            label
        );
        assert_eq!(
            legacy::restore(&context).unwrap().state,
            CharacterState::default()
        );
        assert_eq!(
            shadow.context(branch, Some(at), owner).unwrap(),
            shadow.context(parent, None, owner).unwrap()
        );
    }
    assert!(
        shadow
            .context(parent, None, owner)
            .unwrap()
            .relationship(PLAYER)
            .is_none()
    );
}
