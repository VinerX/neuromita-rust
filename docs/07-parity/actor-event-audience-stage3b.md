# Stage 3B — physical actor audience for canonical conversations

This slice adds an opt-in **in-process** exact conversation path. The current
GroupTalk / Unity / player publication and response DTOs remain template-scoped.
An existing character template is not converted into its primary actor by this
path, nor are past template witnesses attributed to an instance.

- `ActorConversationMessage` records one immutable text message via the guarded
  repository append. The exact author, targets, participants and witnesses are
  canonical; targets and participants never acquire knowledge on their own. A
  character author is included among the witnesses.
- `EventDraft.actor_audience` is present only for exact messages. Each
  character reference in all four roles must exist in the branch's session. A
  message has either an exact audience or legacy author/witness fields, never
  both. The old JSON omits the new field altogether.
- `TimelineRepository::read_actor_events` verifies the supplied ActorKey
  against the branch session and registered roster, and returns direct exact
  witnesses in sequence order and within the requested fork prefix. The SQLite
  path filters in SQL; it is not an indexed actor projection or a semantic
  retrieval cache.
- Legacy views cannot consume exact events. Template-scoped knowledge grants
  and causal links to exact events are rejected, including when replaying
  archive receipts. Exact messages do not start a request or accept causal
  reply/react links until the actor-aware admission/projection stage.
- Native archive v2 still reads messages with the old shape. New exact events
  and their actor IDs round-trip in v2 with roster validation against receipts;
  an older binary with strict unknown-field checks cannot read the new exact
  events. The old native importer rejects that unknown field during archive
  decoding, before writing assets or Timeline facts. Existing v1 refusal and
  explicit Python import behavior are unchanged. Do not share a database with
  exact facts with a pre-3B binary: the SQLite schema number is unchanged here
  and an old reader can fail when it reaches the first new fact. Before
  enabling a public writer, choose explicit archive and database
  format/capability negotiation; never downgrade by silently mapping an
  instance's witnesses to its template.

Next: connect request admission, actor-aware effective knowledge and projections
(stage 3C), then retrieval caches keyed to the actor (3D), and finally the
public addressing contract and group dialogue (3E).
