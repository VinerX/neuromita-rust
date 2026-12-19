# Desktop gameplay parity follow-up — 2026-12-20

Python reference: `3af1fef9c21d8120836c25858319a293a73a5fdd` (consolidated).
Upstream Rust main verified against GitHub: `cd0c817366ae03fc79042af0482aaaca40cfd732`.
Unity reference: `11e88224fa9c8ff9bc3c29e33b6e114a0caefcd6` (consolidated).
The local gameplay run at Rust `9dfa1fc20` covered Unity Sandbox and Hardcore, real Gemini and Silero, camera ingress, action delivery, session transitions and recovery. The user's subsequent playtest identified substantial desktop omissions. This document tracks the additional work required before acceptance.

| Python user capability | Rust implementation / remaining work | Acceptance |
|---|---|---|
| Context for last request and the request/response of an individual reply | Existing diagnostic viewer; repair the request selection and read-only access. Trace retention is process-local and bounded; durable per-message contexts remain open. | Open the viewer from an actual Unity reply including a reply from another character, inspect prompt/request/response and token usage; inspect past replies after restart. |
| Token/context and cost strip | The diagnostic model has actual input/output/total and estimated usage. The always-available strip, cache usage, cost and context-limit information remain open. | Compare the display with actual provider usage and distinguish estimates. |
| Right-click message operations | Copy, edit player text and hide exist. Context actions under development. Regenerate and regenerate from an earlier message need safe branch/effect semantics; verify retry and menu scope against Python. | Exercise each action with ordinary and Hardcore history, preserving unrelated actors' events. |
| Debug display and actions | System-message and timestamp settings, structured-output mode and diagnostic viewer exist. Unity action execution receipts were incorrectly shown as player-like World messages; projection corrected in `9fbe4b7b4`, regression passed. Thinking, default expansion, no-game schema restrictions, debug injection and snapshots require audit/implementation. | Toggle in Sandbox, restart to verify settings, confirm gameplay data and provider context remain correct. |
| Images and camera | Manual file/screen/webcam capture and game on-demand camera exist; image preview had an unnecessary write-mode guard. Quality/dimensions, continuous capture, auto-attachment, periodic image requests, TV observation metadata/subtitles, separate image-description provider, and image retention/cleanup need comparison. | Actual image-only and multimodal turns, visual series/TV, camera options and retention with copied profile. |
| RAG and memory | Core supports keyword/FTS/vector/fusion modes and installed embedding/reranker selection, results/content/window bounds, lexical memory deduplication and character graph maintenance. Python exposes pipeline presets, external embeddings, graph extraction and TTL, history compression and TTL, memory limits, query tail, weights, keyword/FTS tuning, combine/cross-encoder tuning and RAG diagnostics. Compare actual runtime consumers before implementing controls. | Same corpus with each retrieval mode, configured provider and visible sources, excluded/revoked items, retention and index maintenance. |
| Character voices | Local VoiceSet import and legacy Models migration exist. PythonBuildDev contains six character-specific WAV/TXT pairs and RVC checkpoints; publisher identity and online catalog are not configured in the local build. The current Silero-only setup has generic synthesis. | Import local resources, verify character-specific selection and actual synthesis/voice conversion, keep source unchanged. |
| Same-template multiple Mitas | Explicitly out of scope at the user's direction because current Unity cannot instantiate this scenario technically. | Revisit when Unity supports it. |

Reference source locations in the Python checkout:
- `src/ui/chat/message_widget.py`, `src/ui/dialogs/context_viewer_dialog.py`, `src/ui/settings/debug_settings.py`, `src/ui/pages/sandbox_page.py`.
- `src/ui/settings/screen_analysis_settings.py`, `src/controllers/capture_controller.py`, `src/ui/chat/image_series_widget.py`.
- `src/controllers/gui/rag_memory_controller.py`, `src/managers/rag/`.
- `src/utils/__init__.py:get_character_voice_paths`; Rust `src/ai_runtime/legacy_models.rs`.

The work is open. User-data migration is postponed until these gameplay and interface acceptance gaps are addressed. Existing Rust capture simplification in upstream `afb789506` removed automatic capture controls; their absence must be considered when evaluating parity. Keep the existing typed Core owners and preserve current game data.
