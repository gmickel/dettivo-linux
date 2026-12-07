# 0107. Spoken phrases, one-step teaching and a Return after the text ease daily dictation

Status: Accepted 2026-12-07

## What this gives you

Dictating into a coding agent, a terminal or a chat no longer ends with the same keystrokes after every take. Say "stop dictation" to finish a hands-free take. Say "my clipboard" to drop copied text into the dictation. `[insert] submit_apps` presses Return in the apps you list. When the engine mishears a name, `dettivo vocabulary learn --heard clay --term Clef` (or **Correct & teach** in History) fixes the next take. Every setting is off until you set it, so nothing changes for anyone who does not.

## Situation

A dictation into an agent prompt took a key press to start, a key press to stop and Return to send. A clipboard snippet meant pasting by hand, and a misheard name meant editing `config.toml`. Four constraints shaped the answer:

- Whisper, the default engine, transcribes a take only after it ends. Rounds decode during the take for Parakeet on a GPU alone (ADR 0102), so nothing could hear a spoken command mid-take on most setups.
- Wayland gives no client the keyboard of another. Dettivo cannot watch for a bare Escape after it typed, and it cannot watch what the user corrects in the target app.
- `config.vocabulary.add` with `extend` (ADR 0101, ADR 0104) already appends an entry, or gives an existing entry new `sounds_like` spellings, under the daemon's edit lock without touching comments.
- History stores each take's text, and the clipboard can hold a password.

## Decision

- **Stop phrase.** `[dictation] stop_phrase` (empty by default) is heard only in a hands-free take: one a toggle started, or a hold take a double tap locked (the daemon marks the take with `Session::set_hands_free`). A `dictation-stop-phrase` thread beside the capture finds pauses: 400 ms of 30 ms windows below the silence floor, or 25 dB under the take's loudest window so far, whichever is louder. At each pause after new speech it transcribes the take's last 4 s through the take's own engine and request. When the text's last whole words are the phrase (lower case, punctuation at word edges ignored, `dettivo_language::phrase`) and no speech arrived while the engine worked, the take ends as a release at that moment would. Before the text step, the worker strips a trailing phrase from a hands-free take's text, with any `,` `;` `:` or dash before it, whether the phrase or the key ended the take.
- **Clipboard phrase.** `[dictation] clipboard_phrase` (empty by default) is replaced at insertion, after the text step and after a continuation join, by the clipboard's text verbatim. The daemon's inserter reads the clipboard once, only when the phrase was said, and before a `clipboard_paste` delivery overwrites it; X11's `STRING` is read as ISO-8859-1. A clipboard with no text leaves the phrase. History keeps the take as said.
- **Return after the text.** `[insert] submit_apps` (empty by default; an exact app id in any ASCII case, or a prefix ending in `*`) and `[insert] submit_delay_ms` (100) schedule a Return after a take whose outcome is `inserted` into a verified window of a listed app whose own identity the probe named. The Return carries its take's job id. A `dictation-submit` thread waits out the delay, so the session finishes at once. It then calls `Service::press_return`, which probes the focus under the insertion lock, checks the take's guards (app id, pid, window), refuses a Dettivo window and presses Return as a key through the first keystroke backend that reaches the window (`Backend::press_return`: `KEY_ENTER` through libei's keyboard and ydotool, `Return` through xdotool and the virtual keyboard's keymap), with the origin check before the key. `dictation.cancel` and the cancel chord first drop a Return still waiting (scoped by `expected_job_id`), then act on the session; with no session left, `dictation.cancel` answers with the Return's job, `succeeded`, message `submit cancelled`. A bare Escape is not bound.
- **Teach.** `dettivo vocabulary learn --heard <words> --term <term>` and History's **Correct & teach** send `config.vocabulary.add` with `extend` and the one entry `{ term, sounds_like: [heard] }`. No new method is added: the existing one already writes under the edit lock, skips a spelling the entry lists and refuses one past a limit. Heard words equal to the term are refused before any call.

## Consequences

- A hands-free take with a stop phrase costs one 4 s transcription per pause after speech; a hold-to-talk take and an empty phrase cost none. A pause can end the take only after the phrase has been transcribed, so the take ends about one decode after the 400 ms pause: tens of milliseconds for Parakeet on a GPU, more for Whisper on a CPU. The thresholds are unmeasured on live microphones. `crates/dettivo-session/tests/stop_phrase.rs` and the unit tests in `worker/phrase.rs` hold the behaviour on synthetic audio.
- A match from a decode that new speech outran is dropped, and the next pause decodes again.
- The phrase is matched in the watch's own transcription of the last 4 s and stripped from the take's final text. If the final transcription spells the phrase differently from the watch's, the take still ends but the phrase stays in the text.
- A Return goes only where the text went. `crates/dettivod/tests/submit.rs` drives a toggle take into the QA mock window: the Return follows after the delay, and a `dictation.cancel` within it leaves the text alone. `dettivo dictation reinsert-last` carries no window guard, so it sends no Return.
- With the default 100 ms delay, cancelling the Return is in practice out of reach; `docs/insertion.md` says to raise it.
- The clipboard is read through the same snapshot path as `clipboard_paste` (32 MiB, 1 s), for its first text type. The QA mock has no clipboard, so the read is covered by unit tests of the substitution and of the type choice, not end to end.
