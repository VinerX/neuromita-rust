# Stage 3C — exact context admission and write fence (first slice)

This extends [3B](actor-event-audience-stage3b.md) for trusted, in-process
callers, not the public wire or the current generation dispatch. The existing
`TimelineTurn.owner` acceptance fence stays unchanged.

- `SessionWorkspace::capture_actor_context` pins an exact `ActorKey`, session
  branch, selection generation and history cutoff. Only exact facts directly
  seen by the instance enter the projection; the requested trigger must appear
  in that projection. Template history and another instance's history are
  never used as fallbacks.
- `reset_actor_context` appends one system-owned fact addressed to and visible
  to one instance. Its sequence becomes the instance's context epoch. A fresh
  projection omits messages before the reset; historical reads at the old
  prefix and raw direct-witness reads still see their original facts. The
  capture entry point, not the raw observation reader, supplies context.
- `AppendGuard` has distinct template and actor context variants. The exact
  variant permits only one character text message from the captured actor per append.
  In the normal append transaction SQLite verifies the selected generation,
  branch/session ownership, current exact reset epoch, and continued knowledge
  of the original trigger within the captured prefix. In-memory workspace
  provides the selection gate and its repository verifies the same context
  and output ownership during the exclusive write.
- A template reset or another instance's reset cannot invalidate this exact
  fence. A reset on the captured instance or selection ABA must reject the
  pending write, not silently use the primary template.

Remaining: pass exact context through request/presentation lifecycle and bind
that lifecycle's idempotent admission and effect-owner rules; implement aligned
actor-aware projections for state/variables/memory before 3D retrieval. This
slice does not introduce an exact generation or effect path, does not support
exact reply/react causal links yet, and does not stand in for the existing
request lifecycle. Legacy wire DTOs and archive v1 policy are unchanged.
Before exposing public write paths, choose explicit forward-compatibility
policies for native archives and SQLite; exact facts remain opt-in in-process.

## Verification on Windows

The first native SQLite-only run passed all 6 exact tests, including the two
new context/epoch tests. The following targeted legacy run passed 9 of 10:
the one-prefix fixture was creating a different session from its owning
`SessionTimeline`. The review patch fixes the fixture without changing its
single-read assertion or the production session guard. The follow-up also
adds a native archive-v2 round-trip for exact reset. Windows interrupted that
rebuild before the test runner started; the two follow-up checks are pending.

Repeat when the test machine is free (no rebuild was attempted during live
Unity/Python testing):

```text
cargo test --lib --no-default-features --features sqlite-system --locked --offline --jobs 1 -- --test-threads=1 timeline::actor_events_tests:: timeline::selection::tests:: timeline::context_read_tests:: history_reset_forgets_and_explicit_reveal_can_restore_exact_id revisioned_forget_reveal_is_not_retroactive_and_does_not_leak same_branch_admission_archive_roundtrip_and_tamper_rejection sqlite_reopen_preserves_epoch_and_revisioned_knowledge guarded_append_checks_reset_and_trigger_at_commit_time accept_rejects_a_turn_captured_for_another
cargo check --test timeline_core_sqlite --test timeline_reply_revision --no-default-features --features sqlite-system --locked --offline --jobs 1
```
