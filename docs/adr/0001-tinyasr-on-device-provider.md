# TinyAsr on-device speech recognition provider

Mimi needs local offline speech recognition on desktop and Android. TinyASR (`tinyasr` crate, Apache-2.0) ships 30–38 MiB int4 language packs, each covering a fixed group of languages, and a streaming session with built-in VAD and end-of-turn detection that recognizes exactly one language at a time.

We add `ProviderKind::TinyAsr` as an on-device provider sibling of Apple Speech: no credentials, shown in the local provider group, source language always explicit (no auto detection), on Windows, macOS, Linux and Android. One pack manager in `shared/mimi-runtime` owns the fixed pack catalog (pinned Hugging Face revision, per-file sha256), on-disk storage, downloads, cancellation, deletion and source-language resolution; desktop exposes it through Tauri commands with a revisioned support snapshot and throttled progress events, Android through `exchange` operations with handle-and-poll like `app_update`. The selected source language resolves to its pack; variants TinyAsr does not distinguish collapse to one model language code and uncovered languages are not offered. Packs are downloaded only by explicit user action, one at a time, without resume, sha256-verified before atomic rename, using the global proxy (desktop) or system proxy snapshot (Android); starting a session without its pack fails with a prompt to download, and a corrupt or mismatched pack is treated as not installed. An installed pack is loaded once and shared read-only across the system-audio and microphone lanes, each lane keeping its own single-threaded `Session`. On desktop, active glossary source terms are passed to `set_context_phrases` when the session starts.

## Considered Options

- An explicit pack manager independent of source language: rejected for v1; language-driven resolution matches Apple Speech and avoids a second selection surface.
- Auto-download on first use, or resumable downloads: rejected; a surprise 35 MiB download is unacceptable and resume buys little at this size.
- Loading the model per lane: rejected; doubles the ~120 MiB resident model.
- Spoken language detection (`tinylid`) and paragraph splitting (`tinypar`): deferred; neither has a precedent among existing providers.

## Consequences

- Adding `tinyasr` to the JNI dependency graph changes `Cargo.lock`; `android/native-licenses/shared-core.txt` must be regenerated or Android builds fail verification.
- The provider must be added to exhaustive registries on both ends: `ProviderKind`, Android `ServiceProvider`, icons, help, and provider copy generated from `shared/provider-copy.json` across all locales.
- Android has no glossary feature, so glossary biasing applies to desktop only.
