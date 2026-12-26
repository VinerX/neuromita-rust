# Rune desktop development

Rune is the desktop frontend. Run Cargo from the repository root to use the vendored dependencies. Local dev and test builds use Cargo incremental compilation for the core and binaries. Release builds keep the Cargo default. CI can disable the cache with `CARGO_INCREMENTAL=0`.

On Windows with PowerShell 7, run `./scripts/build-rune-dev.ps1` for repeated UI edits. It uses Rust 1.100.0, the Cargo debug cache and rust-lld for the final executable. Pass `-NoCache` to disable incremental compilation for that invocation. Use `-Linker msvc` to compare linkers independently. Compare the same edit on the same power plan after dependencies are ready. Time cache creation and unchanged rebuilds separately.

The native GUI owns an existing `DesktopRuntime` and launcher controller. `desktop-common` contains the shared protocol and adapters; the Rune state projects Core updates. Actions are dispatched through the existing command channel. No second application service is introduced. `--ui-preview` deliberately runs isolated mock data and does not resolve a portable profile, start Core/AI workers, or execute launcher commands. It is not a fallback for normal startup.

```powershell
cargo +1.100.0 build --locked --offline --bin neuromita
.\target\debug\neuromita.exe
.\target\debug\neuromita.exe --ui-preview --snap home.png --tree home.json --size 1440x900 --scale 1 --settle
.\target\debug\neuromita.exe --ui-preview --script scripts/rune-ui/locale.json --snap english.png --tree english.json --size 1120x680 --scale 1 --settle --fps 10 --at 1.1
```

Semantic colors live in `theme.rs`. Declare active UI text in the sources registered in `localization/sources.json`. When retiring a declaration that still has translations, move its exact ID and source text to `localization/retained.json` as a pair. When reusing the ID in a view, remove the retained pair in the same change. Run `cargo +1.100.0 test --locked --offline --test localization` to check the catalog. Live language changes await the Core settings persistence acknowledgement, then rebuild the view in place. Preview language changes are synchronous and exercise the same view localization without writing settings.

Use `cargo +1.100.0 test --locked --offline --test rune_resource_features --test rune_model_operations --test rune_engine_speech_features` for resource pages, model operations and speech controls. Use the regular executable with an isolated `--data-dir` to verify startup, model loading and shutdown. Preview timings only cover the renderer and its fixture. For gameplay acceptance record the executable hash and the Unity project, scene and Play Mode result.

## Preset deletion in a compact workspace

The `api-delete` scene uses the preview catalog with an active preset and inherited
assignments. It renders without a desktop window and makes no profile changes.

```powershell
.\target\debug\neuromita.exe --ui-preview --scene api-delete --snap target/preset-delete.png --tree target/preset-delete.json --size 1120x680 --scale 1 --settle
cargo test --locked --offline --bin neuromita rune_preset_active_delete_controls_fit_a_compact_window
cargo test --locked --offline --lib confirmed_preset_delete_reassigns_and_then_allows_empty_catalog
```

Check that all three roles appear, equal lists of recipients appear once, and
the consent checkbox and buttons remain below the scroll area. Preview disables
live commands. The client test covers cancellation and layout at three sizes.
The storage test verifies reassignment and reopening after the final deletion.

## Reference Settings: voice and ASR

Use `--ui-preview --scene settings` with the scripts `settings-cloud.json`,
`settings-cloud-characters.json`, `settings-asr.json`, `settings-asr-interactions.json`
and `settings-asr-delay.json`. Capture settled trees at 1560x1040 for voice,
1560x1280 for ASR, and 1120x680 for compact ASR. The `verify_settings05.py`
checks the six corresponding trees (`cloud`, `characters`, `asr`, `interactions`,
`delay`, `asr-compact`). Audio hardware and actual worker lifecycle are not
certified by preview. The voice contour is a native quadratic path, with a
solid semantic surface color; no screenshot or embedded Slint widget is used.
