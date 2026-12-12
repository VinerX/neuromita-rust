# Stage 3D: exact local history retrieval

The first slice scopes context-read versions, retrieval evidence keys and
fusion to either a legacy character template or an exact session/actor key.
A legacy renderer rejects exact evidence rather than reinterpreting it under
the primary actor's template. In-process exact keyword history uses only the
captured canonical audience and reset-aware prefix; it neither accepts raw
candidates from callers nor invents access from targets or participants.
The result includes the immutable version even if there are no hits.
Searching a historical snapshot is inspection, not authorization to dispatch
its data to a provider.

No wire DTO, stored format, export, production entry point, or generation
dispatch is changed. Template summary cache keys use tagged owners but still
store only existing template projections. Exact history has no semantic
conversion and does not touch the embedding cache. Semantic cache/session
identity, versioned dispatch authorization, retrieval of exact non-history
state and public callers are deferred.
