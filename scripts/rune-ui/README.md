# Rune desktop migration — first cutover

The default Cargo features now use Rune, not Slint. The old Slint source is retained for reference and explicit `--no-default-features --features sqlite-system,gui,mcp` builds; its full legacy build is not validated by this cutover.

The native GUI owns an existing `DesktopRuntime` and launcher controller. `desktop-common` contains the shared protocol and adapters; the Rune state projects Core updates. Actions are dispatched through the existing command channel. No second application service is introduced. `--ui-preview` deliberately runs isolated mock data and does not resolve a portable profile, start Core/AI workers, or execute launcher commands. It is not a fallback for normal startup.

```powershell
cargo +1.100.0 build --locked --offline --bin neuromita
.\target\debug\neuromita.exe
.\target\debug\neuromita.exe --ui-preview --snap home.png --tree home.json --size 1440x900 --scale 1 --settle
.\target\debug\neuromita.exe --ui-preview --script scripts/rune-ui/locale.json --snap english.png --tree english.json --size 1120x680 --scale 1 --settle --fps 10 --at 1.1
```

All semantic colors are defined in `theme.rs`; localization declarations live in `strings.rs`. UI changes not introducing strings do not invalidate localization generation. Live language changes await the Core settings persistence acknowledgement, then rebuild the view in place. Preview language changes are synchronous and exercise the same view localization without writing settings.

Home/About/desktop shell are the first visual slice. Settings, Releases, Sandbox, AI Hub and onboarding have partial real adapters. Gallery, Wiki and Logs are explicit migration placeholders. Settings model management, full voice capture, AI Hub installation/configuration and other old views remain to be ported before feature parity. No Windows run has been certified by this slice.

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
