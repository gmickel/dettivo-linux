# Dictation

A compositor binding can dictate: `dettivo dictation start` records the microphone, `dettivo dictation stop` transcribes the take through the engine and model the session froze at its start, applies the raw text pipeline and hands the text to the desktop, and every transition is published on the event stream so the OSD, the bar and the GUI show the same state. One session runs at a time; a second start is refused, a cancel drops everything, and a device that vanishes ends the session cleanly with a reason the next start does not inherit.

## From a binding

```
dettivo dictation press                    # push to talk: bind to a key press
dettivo dictation release                  # bind to the release
dettivo dictation start --language en     # start a take from a script
dettivo dictation stop                     # finish it
dettivo dictation stop --print             # finish it and print the text instead of inserting it
dettivo dictation toggle                   # one binding for both
dettivo dictation cancel                   # drop the take
dettivo dictation status                   # is a session active, what is it doing
dettivo dictation reinsert-last            # hand the last transcript over again
dettivo dictation pause                    # close the always-ready microphone until resume
dettivo dictation resume                   # let it open again
dettivo events --follow --topic dictation.state --topic audio.level
```

`press`, `release`, `toggle`, `reinsert-last`, `pause` and `resume` are Linux additions; the other verbs map one to one to `dictation.start`, `stop`, `cancel` and `status`. `press` and `release` feed the daemon's hold key, which finishes a take whose release the compositor dropped, ignores a repeating key and locks recording after a double tap ([docs/hotkeys.md](hotkeys.md#what-a-press-does)); `start` and `stop` act on the session directly. `dettivo setup hyprland` (or `sway`, `niri`) writes these bindings for you with the chords from `[hotkeys]`, and on GNOME and KDE the daemon binds the same actions through the portal ([docs/hotkeys.md](hotkeys.md)). `events --follow` subscribes and prints one JSON line per notification (`--json` prints the raw `params` object; `--count N` stops after N events).

## The session

```
idle ──start──▶ recording ──stop──▶ transcribing ──▶ inserting ──▶ idle
                   │                    │
                   └─cancel / device lost / maximum reached ──▶ cancelled | failed ──▶ idle
```

- **start** takes the single dictation slot before anything else happens, so two concurrent starts never both succeed: the loser gets `CONFLICT` with detail kind `sessionActive`. A dictation may start while a meeting records, on an engine process the meeting does not use ([docs/meetings.md](meetings.md#dictating-during-a-meeting)). Before the microphone opens the focused window is recorded as the session's target (`dictation.status.target`), unless the caller passed one with `expected_target_bundle_id` and `expected_target_pid`. The policy is frozen here: provider and model from `[speech]`, language and mode from the request or `[dictation]`, the vocabulary prompt, the replacement table, the maximum duration and the audio retention rule. A `[speech]` change during a session applies to the next one. A model that is not on disk answers `NOT_FOUND` naming it and the `dettivo speech download` command to run; a mode string that is none of `raw`, `polish`, `deterministic_polish` or `enhanced` is `INVALID_PARAMS` naming the four. The `[polish]` rules and the `[llm]` section are frozen here too, so a rule you change during a session applies to the next one.
- **recording** captures 16 kHz mono through PipeWire (a pinned `[audio] input_device` or the default source), meters it onto `audio.level`, and writes the take under `$XDG_STATE_HOME/dettivo/sessions/<job>/`. The session stops itself at `[dictation] max_duration_seconds`. A default source that moves or a pinned device that vanishes ends the session `failed` with the reason; the next start records on the new device.
- **transcribing** passes the take through the speech gate, then sends it to the engine with the frozen language and vocabulary (see [The speech gate](#the-speech-gate)). A take the gate finds silent never reaches the engine and ends `cancelled` with `reason` `silence: level` or `silence: voice`, and the pill says "Nothing heard". An engine crash fails the session (the reason names the engine, never the audio) and the supervisor restarts the engine on the next use.
- **inserting** runs the mode step (the raw layer, then Polish and the model rewrite when the mode asks for them, [docs/polish.md](polish.md)) and hands the text to the insertion chain ([docs/insertion.md](insertion.md)) in raw mode with the window captured at start as the guard; the result names the backend that typed or pasted it. A focus that moved to another window meanwhile refuses the insertion with `CONFLICT` (checked again right before the backend types), an origin the probe could not name at start sends the text to the clipboard with reason `origin_unverified`, a backend that may have typed a prefix ends the insertion as `failed` with reason `partial_delivery` and the text is never typed twice, and when no backend is available it reports `failed` with the reason; the transcript is kept either way, and `dictation.stop` reports the outcome in its `insertion` block.
- **stop --print** finishes the take and runs the mode step like `stop`, then prints the text on standard output and inserts nothing; the history item records the insertion as `printed` and the pill shows the take as done with no window named. It waits up to 60 s for the transcription. It exits 0 with text and 6 (`NoSpeech`) when no speech was heard, so a script or a terminal agent can read a dictation with `text=$(dettivo dictation stop --print)`. `--json` prints the whole result with the text in `text`.
- **A printing stop that comes too late**, once the take's text was already handed to the inserter by another stop, is refused with `CONFLICT` kind `sessionDelivering` instead of printing a take that was typed.
- **A silent take** answers `stop` and `stop --print` alike with `CONFLICT` kind `noSpeech` ("no speech was heard"), and the CLI exits 6.
- **idle** is published after the item is in the history store ([docs/history.md](history.md)) with the transcript, the insertion result, the app, the engine and model and, when `[history] keep_audio` is on, the take moved into the item's directory; the session keeps the last transcript for `reinsert-last` too, and after a restart `reinsert-last` reads the newest item from the store. A store that fails puts `history: <why>` on this state's `reason` and the insertion stands.

## First and last words

A take keeps the word you started as the key went down and the word you were finishing as you let go ([ADR 0093](adr/0093-a-take-runs-from-the-pre-roll-to-the-release-tail-and-a-tap-is-no-take.md)).

- **Release tail.** When you let go in the middle of a word, recording continues for 200 ms after the release, then the take closes. When the last 150 ms before the release held no speech by the gate's own rules (below), the take closes at the release instead, so its text is ready about 180 ms sooner. Most releases end that way: 46 of the 52 takes in one user's History did. Typing still starts no earlier than 250 ms after the stop ([insertion](insertion.md)), so on a short take the typed text gains less than the `inserting` event and `dettivo dictation stop --print` do. If the microphone stops delivering audio during the tail, the take closes 100 ms after the last audio. `dettivo dictation release` and `stop` answer once the take has settled, at least 200 ms after the key came up when the take ended on speech.
- **Taps.** A press released within 300 ms is a tap. It never reaches the engine, plays no stop cue, leaves nothing in History, and the session ends `cancelled` with `reason` `tap`. `release` answers `discarded`; `stop` and `toggle` answer `CONFLICT` with `kind = sessionCancelled`. The hold key uses the same 300 ms for its double tap ([docs/hotkeys.md](hotkeys.md#what-a-press-does)).
- **Pre-roll.** With `[audio] keep_microphone_ready = true`, the take starts 450 ms before the press. The daemon times the press from when the binding's call reached it, so a press that waits behind a loading engine keeps its moment. With the setting off, which is the default, the microphone opens on the press and the take starts with the first audio the stream delivers.

Both the tail and the tap rule apply whatever the setting says.

### Keeping the microphone ready

`keep_microphone_ready = true` keeps one capture of the microphone open while dictation is idle and holds the last 10 seconds in memory ([ADR 0092](adr/0092-dictation-can-keep-the-microphone-ready-and-it-is-off-by-default.md)). What it costs:

- **The microphone indicator stays lit** whenever the daemon runs, the session is unlocked and no meeting records.
- The ten seconds never leave the daemon. No event, method or file carries them, and the daemon overwrites them continuously. Only the take, from 450 ms before the press to the end of its release tail, is written, and History keeps it under `[history] keep_audio` and `audio_retention_days` as before.

The daemon closes the capture when you turn the setting off, while the screen is locked or your session is switched away, while a meeting records, and while you pause it. `dettivo dictation pause` closes it before it returns and keeps it closed until `dettivo dictation resume` or the daemon restarts; the configuration stays as it is, and a key press still dictates, opening the microphone for that take only. A meeting start closes it before the meeting opens the microphone, and it reopens once the meeting's capture has ended. A dictation during the meeting opens a capture of its own for the take and has no pre-roll.

The daemon hears of a lock from Hyprland, which reports every locker, Omarchy's lock screen included, and from logind's `LockedHint`, which GNOME and KDE set. On another desktop whose locker leaves logind alone, the capture stays open while the screen is locked. `dettivo doctor` shows which one the daemon follows: `closes when the screen locks` on Hyprland, a warning that only lockers setting `LockedHint` count, or `no lock signal` when it has neither.

A moved default source or a lost device reopens the capture on the new default within a quarter second. A pinned `[audio] input_device` that disappears leaves the capture on the default until the pinned device returns, and a changed `input_device` moves the capture to it. When it cannot open, `dettivo doctor` shows `microphone ready failed: <why>` and the daemon retries every two seconds; dictation meanwhile opens the microphone on press. A PipeWire restart ends the capture with `PipeWire went away`: until PipeWire is back a press fails with that reason, and within a second of its return the daemon reconnects and the capture reopens on its own. A daemon started before PipeWire connects the same way once PipeWire starts; until then a press fails with `PipeWire is not running`. `dettivo audio` and `audio.devices` report the same state in `microphone_ready` (`off`, `open`, `closed` with the reason, or `failed` with the reason) and the lock source in `lock_signal` (`compositor`, `logind` or `none`). The switch is under Settings / General, Microphone.

`dictation.status` reports `is_active`, the job (`listening with whisper/large-v3-turbo`, progress as a fraction of the maximum duration) and the `target` captured at start; `system.health` reports `recording_state = dictation` and one active job while a session runs.

## The speech gate

The gate keeps an empty or noisy take from pasting the filler an engine invents for silence ([ADR 0081](adr/0081-a-dictation-take-passes-a-speech-gate-and-its-text-passes-output-guards.md)). The take holds what you recorded up to 200 ms after the release, plus at most one capture quantum (about 21 ms) that PipeWire may deliver before the stop runs, so a sound in that tail does count. A take that ended in silence holds instead up to the first 32 ms voice window boundary at or after the release and after what the speech check already ran; the stop cue plays after the take closed and never counts ([ADR 0082](adr/0082-a-take-ends-at-the-stop-within-one-capture-quantum.md), [ADR 0093](adr/0093-a-take-runs-from-the-pre-roll-to-the-release-tail-and-a-tap-is-no-take.md)). The gate never trims a take that passes.

1. **Level.** The loudest 30 ms window of the take, with its DC offset removed, must reach `[dictation] silence_dbfs` (-50 dBFS). A click or keyboard thump stays under it, and a quiet word at -45 dBFS passes. A take shorter than 30 ms is silence.
2. **Voice.** When `whisper/silero-vad` is downloaded, the Silero model looks for speech in the take on the CPU (threshold 0.4, at least 160 ms of speech), so a fan, a music bed or breathing is silence while a whisper and a single "Ok" are not. `speech.models.download` fetches it with any speech model, and `dettivo speech download --model silero-vad` fetches it alone. Without it the level decides alone, and `dettivo doctor` names the model and that command on its `voice gate` row. Right after the daemon starts, a model on disk that has not been hashed yet shows as `unverified` on that row; the daemon checks it before the first take that uses it, so no download is needed.

The voice check runs while you speak. Each piece of the take goes to the Silero model as it is captured, and the model carries what it heard from one piece to the next. At the release only the audio it has not heard yet remains, mostly the 200 ms release tail, so the verdict is ready within a few milliseconds whatever the take's length. The same check tells the release whether the take's last 150 ms held a voice: the level stage judges that stretch first, and when it hears sound, a Silero window there that reached the 0.4 threshold keeps the tail ([ADR 0093](adr/0093-a-take-runs-from-the-pre-roll-to-the-release-tail-and-a-tap-is-no-take.md)). It is the verdict a check over the whole take gives, to the millisecond of speech found. A check that fails during the take leaves the release to check the whole take, as before ([ADR 0097](adr/0097-the-speech-check-hears-the-take-while-it-is-captured.md)).

A take that passes reaches the engine at least 1.5 s long, and a Parakeet take gets 400 ms of trailing silence so the engine reaches its last word. When the padded take comes back with no text, the session recognizes it once more as captured, because Parakeet v3 empties some short takes once silence is appended. The engine's text then loses, per segment, a decoder loop (the words before it stay), the silence hallucinations and blank markers the meeting filter drops (`thanks for watching`, `[BLANK_AUDIO]` and their kin), and an echo of the whole vocabulary prompt when the prompt has two or more terms. Dictating the one listed term still pastes it. On Whisper, each listed term has already passed the engine's own check ([Vocabulary](#vocabulary)). A take whose text ends up empty completes without an insertion, and the pill says "Nothing heard".

## While you hold the key

A Parakeet take on a GPU is transcribed while you speak, so letting go leaves only its last few seconds to transcribe ([ADR 0102](adr/0102-dictation-decodes-in-rounds-while-the-key-is-held.md)). On an RTX 4090 a two-minute take shows its text 273 ms after the release at p50, against 841 ms when the whole take was transcribed after the release, and a 30 s take 88 ms against 349 ms. On the FLEURS benchmark the words are as accurate as one transcription of the whole take ([benchmark report](reports/benchmarks/dictation-rounds-2026-11-07.md)).

- **Rounds.** Every 1.5 s the daemon transcribes the take so far. Once a take passes a minute, the words 20 s or more behind the newest audio are settled, and each later round transcribes from 20 s before the settled words to the newest audio.
- **The release.** When only silence followed the last round, by the speech check, that round's words are the text and nothing more is transcribed. Otherwise the daemon transcribes about the last 4 s plus 2 s before them, and joins the words at a pause by their timestamps.
- **When it steps aside.** A round that would overrun the next one is skipped. When no round finished in the last 20 s of the take, the last round heard audio the take was later cut before, or every round failed, the release transcribes the whole take as before. Whisper, a CPU backend and a take shorter than 1.5 s always transcribe the whole take, and so does a take whose engine moved itself to the CPU during the hold. History records how the release decoded a take with rounds in its `timings` as `release_decode` (`tail`, `silence` or `whole`).

Capture never waits on a round, and every captured sample reaches the take. The speech gate judges the whole take as before. Every round and the release carry the take's vocabulary, so Parakeet rescores towards the terms in each window it transcribes, and the output guards, the replacements and the rest of the text step run on the joined text.

## Say it to finish

With `[dictation] stop_phrase = "stop dictation"`, a hands-free take ends when you say the phrase and pause, so you can finish a long dictation without reaching for the keyboard. The phrase is left out of the text, together with a comma, colon, semicolon or dash just before it: "Send the report, stop dictation." inserts "Send the report". A take of the phrase alone inserts nothing. A take is hands-free when a toggle started it (`dettivo dictation toggle`, the toggle chord) or a double tap locked a hold ([docs/hotkeys.md](hotkeys.md#what-a-press-does)); a hold-to-talk take and a take `dettivo dictation start` began never listen for the phrase.

- **Matching.** The phrase matches as whole words, in any case and with any punctuation around the words, so "Stop, dictation!" ends the take and "stop-dictation" or "nonstop dictation" do not. It must be the last words before the pause; said mid-sentence, it stays in the text.
- **When it is heard.** At each pause after speech, 400 ms quieter than `silence_dbfs` or 25 dB under the loudest moment of the take so far, the daemon transcribes the last 4 s through the take's engine and checks the last words. That costs one short transcription per pause, only during hands-free takes, and the take then ends as if you had pressed the key at that moment.
- **Finishing with the key.** A hands-free take you finish with the key also drops the phrase when it ends with it.

`stop_phrase = ""`, the default, turns it off ([ADR 0108](adr/0108-spoken-phrases-teach-and-submit-ease-daily-dictation.md)).

## Paste the clipboard by name

With `[dictation] clipboard_phrase = "my clipboard"`, saying the phrase puts whatever text you copied into the dictation at that point: "Fix the error in my clipboard and rerun." types the copied stack trace, path or URL in place of "my clipboard". The clipboard's text goes in verbatim, after the text step, so Polish and Enhanced never rewrite copied code. Every whole-word use of the phrase is replaced, matched as the stop phrase is.

- The daemon reads the clipboard once, as the take is inserted and before a `clipboard_paste` delivery puts the dictation on it, and only when the phrase was said. A clipboard with no text (an image, nothing copied) leaves the phrase as you said it.
- History keeps the take with the phrase, never the clipboard's contents, and `dettivo dictation reinsert-last` reads the clipboard again.

`clipboard_phrase = ""`, the default, turns it off.

## The modes

`raw` returns the engine's text with three deterministic passes: whole-word, case-insensitive replacements from `[dictation] replacements` (`replacements = { teh = "the" }`), spoken punctuation when `spoken_punctuation` is on (`comma`, `period` or `full stop`, `question mark`, `exclamation mark`, `colon`, `semicolon`, `new line`, `new paragraph`, `open quote` and `close quote`, `open paren` and `close paren`, `dash`, `ellipsis`), and whitespace discipline with a capital after a sentence end. A punctuation word after `a`, `an`, `the`, `each`, `every` or `my`, `your`, `our`, `their` or `its` is a noun and stays a word ("a period of three weeks", "a dash of salt"). A spoken mark beside one the engine wrote leaves one mark: the spoken one wins a sentence end ("is it done? question mark." pastes "Is it done?", "send me the report period." pastes "Send me the report."), a comma the engine wrote around a spoken stop gives way and the next sentence keeps its capital ("the report, period, then go" pastes "the report. Then go"), and a spoken comma beside a written one is one comma. So "the exam period" said as words also loses the word: the two read the same. File names, paths, URLs, email addresses, versions, dotted identifiers and backticked spans pass through all three byte for byte: a dot with no whitespace around it is part of the token (`index.ts`, `example.com`, `v1.2.3`, `foo.bar()`), a replacement never rewrites inside one (`example` stays as it is in `https://example.com`), and the sentence end is the dot that whitespace follows, so "open index.ts. Then run it" keeps both. `[dictation] protect_tokens = false` makes every dot a sentence end again. `deterministic_polish` runs that result through the Polish pass — fillers, casing, punctuation, and the preset's repairs for spoken paths, lists and abbreviations — with no model involved. `enhanced` sends the Polish result to a language model and keeps the Polish text whenever the model is slow, missing or wrong, with a notice saying which. Both are [docs/polish.md](polish.md); `polish` is the contract's alias for `deterministic_polish`.

## The event stream

`events.subscribe { topics, buffer }` answers a `subscription_id`; the daemon then sends `events.notify` server notifications on the same connection with `subscription_id`, `topic`, `timestamp` and `payload`, until `events.unsubscribe` or the connection closes. Unknown topics are `INVALID_PARAMS`. Each connection holds up to 256 notifications for a reader that has fallen behind (the granted `buffer` is always 256 until per-subscription depths are enforced); beyond that, events are dropped and counted, and `events.overflow` with the count is delivered as soon as the reader has room again.

| Topic | Payload |
|---|---|
| `dictation.state` | `job_id`, `state` (`recording`, `transcribing`, `inserting`, `idle`, `cancelled`, `failed`), `previous_state`, `reason`; the transition into `idle` from `inserting` also carries `insertion` (`outcome`, `method`, `backend`, `target_app`, `reason`), `first_words`, `timings` (`capture_ms`, `transcribe_ms`, `insert_ms`: where the time after the key release went) and, for the Polish modes, `mode`, `notice` (`kind`, `reason`) and `policy_hash`, so the pill names where the words went without a second request and the QA rig measures the path ([docs/qa.md](qa.md)) |
| `audio.level` | `rms`, `peak` (0 to 1), `source` (`microphone`, or `system` for a meeting's system track) |
| `engine.state` | `binary`, `state` (`spawned`, `loaded`, `unloaded`, `crashed`, `degraded`), `model`, `backend`, `reason` |
| `model.download` | provider, model, state, bytes done and total, error |
| `meeting.state` | the meeting lifecycle with its bounded live metadata ([docs/meetings.md](meetings.md)) |
| `job.progress`, `meeting.segment` | `job.progress` is in [docs/history.md](history.md); `meeting.segment` is in [docs/meetings.md](meetings.md) |

Payloads carry ids and states; the one exception is `first_words` on the completion transition, the transcript's first sentence bounded to 72 characters, which the pill shows for a moment. The daemon's logs never carry transcript text.

## Vocabulary

A vocabulary teaches Dettivo the names and jargon you dictate. Each entry is a term, and an entry can also say how the engine tends to mishear it:

```toml
[dictation]
vocabulary = [
  "Dettivo",
  { term = "Clef", sounds_like = ["clay", "cleff"] },
  { term = "SapienXT", sounds_like = ["sapient x t"] },
]
```

- **Whisper** is primed with the terms only, joined by commas and closed with a full stop, up to 500 characters of whole terms ([docs/engines.md](engines.md)). The `sounds_like` spellings never reach the prompt, so Whisper never learns a misspelling. A prompt can also make Whisper write a term you never said, so each listed term in its output has to earn its place. A run of terms that only repeats the list ("Omarchy, Hyprland." after a sentence or on its own), or a term the model was unsure of, is compared with the same take decoded without the prompt. It stays when that decode heard it too, and otherwise gives way to what that decode heard there. On the benchmark clips Whisper large-v3-turbo writes 10 of the 15 terms with the vocabulary on, against 2 without it, and no term into any of 25 sound-alike sentences or 7 ordinary ones. The second decode runs only when a term needs it and took about 80 ms on a Vulkan GPU; a take without a listed term comes out exactly as before. A listed name said on its own pastes when Whisper was sure of it. An unsure one also stays when the decode without the prompt heard something that sounds like the name or one of its `sounds_like` spellings: "Hyperland." keeps Hyprland and "Oh, Marky." keeps Omarchy, while "Clyde." for Clef and "Omar." for Omarchy give way. A spelling you list in `sounds_like` therefore keeps the term when you say it alone and Whisper hesitates, so list a real word there only when you mean it. On the benchmark's names said alone, 6 of 10 paste and none of 10 sound-alikes said alone becomes a term, the same on two fresh renderings of the clips (5 and 6 of 10).
- **Parakeet** gets each term with its spellings. After it decodes a take, it looks for heard words that could be a term (a listed spelling, most of the letters, a few edits, or one consonant sound off) and asks the model whether the term explains the same stretch of audio about as well as the heard words do. The term replaces them only then, so `clay` in "she shaped the clay" stays `clay`. `[dictation] vocabulary_boost` sets how far the model may be overruled: `off`, `light`, `normal` (the default) or `strong` add 0, 4.0, 5.0 or 6.0 nats per token piece of the term. A case-only difference, a plural or possessive of the term, and anything inside a path, URL or email address stay as heard, and a term under five letters needs a `sounds_like` spelling ([docs/engines.md](engines.md#parakeet)). On the benchmark clips, padded as dictation pads a take, `light` brings back 7 of the 12 terms Parakeet misses and `normal` and `strong` 10 each, with no term written into any of 25 sound-alike sentences or 7 ordinary ones. `strong` sits closest to the edge: less than half a nat more per piece turns "hyper landing" into Hyprland.
- **Enhanced** gets each term with its spellings in the last line of its system prompt, so the rewrite can correct `clay` to `Clef` when the sentence means the product: `Vocabulary (spell these exactly when the speaker means them): Clef (may be transcribed as clay, cleff); SapienXT (may be transcribed as sapient x t); Dettivo`. The first 50 entries go in.
- **Raw and Polish** take nothing from the spellings. A `sounds_like` spelling never rewrites text by itself; `[dictation] replacements` is the tool for a substitution you always want.

A vocabulary holds at most 500 entries, a term at most 64 characters and 16 `sounds_like` spellings. A file, `dettivo config set` or Settings that breaks a limit is refused with the entry named. A term that repeats an earlier one in another case is dropped as the file loads, and the first spelling stays. `dettivo-qa bench vocabulary` measures whether a vocabulary helps ([docs/qa.md](qa.md#vocabulary-term-recall)).

### Importing a list

`dettivo vocabulary import <file>` adds a whole list to the vocabulary in one command, so 200 project names, colleagues and product terms go in without typing each one into Settings. The file is plain text with one term per line:

```text
# Project names
Dettivo
SapienXT = sapient x t, sapien xt
Clef = clay, cleff
```

- A line holds a term, or a term, `=` and its `sounds_like` spellings separated by commas. A line with spellings becomes a `{ term, sounds_like }` entry and a line without them becomes a plain term.
- Blank lines and lines that start with `#` are skipped. A `#` later in a line is part of the term, so `C#` imports as written.
- A term the vocabulary already holds, or that an earlier line already gave, is skipped in any case, the same comparison the file uses when it drops a repeated term. The command lists each skipped line and says whether it repeats the vocabulary or an earlier line.
- The limits above apply to the list as the import would leave it. When a line breaks one (a term over 64 characters, more than 16 spellings, an entry past the 500th, or the list past its size budget), the command writes nothing, exits 4 and names every line that breaks a limit.
- `--dry-run` prints the terms the import would add and the lines it would skip, and writes nothing. `--json` prints the daemon's answer, which names entries by their position among the file's term lines, counted from 0.

The daemon does the import (`config.vocabulary.add`, [ADR 0101](adr/0101-a-vocabulary-import-is-appended-by-the-daemon-under-its-edit-lock.md)). Under the lock every edit of `config.toml` takes, it appends the new entries after the last one in the file, so your comments and the entries already there stay exactly as you wrote them, a term repeated in another case included, and a change Settings saves at the same moment is kept. It reloads the file as it writes it, so the next take uses the imported terms without a restart. Without a running daemon the command exits 2 and writes nothing, as `dettivo config set` does.

### Suggesting sound-alikes

`dettivo vocabulary suggest` finds out how the engine you dictate with mishears your terms, so you do not have to guess the `sounds_like` spellings. Two Piper voices say each term on its own and in a short sentence, the engine transcribes each clip as it would a take, and the command prints what it found:

```text
$ dettivo vocabulary suggest
Dettivo: heard as "the devo", "it table", "the tivo"
Clef: heard as "cleft", "where", "left"
SapienXT: heard right; needs no sounds_like
Omarchy: heard right; needs no sounds_like
Hyprland: heard right; needs no sounds_like
nothing written; --apply would write new sounds_like for 2 terms already in dictation.vocabulary
```

- Without terms it hears every term of `[dictation] vocabulary`; `dettivo vocabulary suggest Kubernetes "Sapien XT"` hears the ones you name, in the vocabulary or not.
- A term is heard right when all four clips come back with it spelt right while the vocabulary is in force. For a clip that still misses, the spelling is what the engine wrote there with no vocabulary, which is the text a `sounds_like` spelling is matched against. A spelling the entry already lists is not proposed again.
- Nothing is written until you add `--apply`; without it the last line says what `--apply` would write. With it, a term the vocabulary holds gains the new spellings in its own entry, keeping its comment, and a term you named that it lacks is added, with its spellings or on its own, since the clips were heard with it in the vocabulary. `--json` prints every clip (what was said, what the engine heard with the vocabulary and without it, and the spelling taken from it) and the daemon's answer under `change`, or its refusal under `error` when a spelling would break a limit; the suggestions are printed either way.
- The spellings belong to the engine that heard them. `--apply` only adds spellings, so after you switch between Parakeet and Whisper, remove the ones the previous engine proposed and run the command again: on the benchmark clips, Whisper given the spellings Parakeet proposed for Clef wrote Clef for a lone "Clay.".
- It proposes the real words the engine wrote, such as `left` for Clef. On the benchmark clips the spellings it proposed kept Parakeet at 13 and Whisper at 10 of 15 terms, as with the terms alone, brought back one more name said alone for Whisper, and wrote no term into a sound-alike or ordinary sentence ([ADR 0104](adr/0104-vocabulary-suggest-proposes-what-the-engine-hears-where-the-vocabulary-misses.md)). Remove a spelling you would rather not list.

The command needs Piper and two of its voices on the machine; nothing leaves it. Install Piper with `pipx install piper-tts` so `piper` is on the daemon's `PATH` or in `~/.local/bin`, and put `en_US-amy-low.onnx` and `en_US-ryan-low.onnx`, each with its `.onnx.json`, from [rhasspy/piper-voices](https://huggingface.co/rhasspy/piper-voices/tree/main/en/en_US) into the `piper` folder of the models directory (`~/.local/share/dettivo/models/piper/` by default). Without them the command names what is missing and exits 1. A term takes about six seconds on a GPU, so a long vocabulary takes a while.

### Teaching a correction

When the engine writes a word wrong, teach the vocabulary the correction in one step and the next take hears it:

```text
$ dettivo vocabulary learn --heard "clay" --term "Clef"
Clef now also sounds like clay
```

- The heard words join the term's `sounds_like` in `[dictation] vocabulary`, in place beside the entry's comment. A term the vocabulary lacks is added with the heard words as its first spelling ("added SapienXT to dictation.vocabulary; it sounds like sapient x t"), and a spelling the entry already lists writes nothing ("Clef already sounds like clay; nothing written").
- History's dictation detail has the same action: **Correct & teach** shows the take's text and asks what the engine wrote and what you said.
- The daemon writes the change through `config.vocabulary.add` with `extend` under the lock every edit of `config.toml` takes ([ADR 0101](adr/0101-a-vocabulary-import-is-appended-by-the-daemon-under-its-edit-lock.md)), so a comment or an edit Settings saves at the same moment is kept. A spelling past the limit of 16 a term, or past the vocabulary's size budget, writes nothing and exits 4 naming the limit; heard words that are the term itself exit 4 too. Without a running daemon it exits 2.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `[dictation] language` | `"auto"` | The language the engine is told; `dictation.start` may override it. |
| `[dictation] mode` | `"deterministic_polish"` | The mode: `raw`, `deterministic_polish` (alias `polish`) or `enhanced` ([docs/polish.md](polish.md)). |
| `[dictation] vocabulary` | `[]` | Terms the engine is primed with. An entry is a term, or a `{ term, sounds_like }` table naming how the term tends to be misheard ([Vocabulary](#vocabulary)). |
| `[dictation] replacements` | `{}` | Whole-word replacements applied after recognition. |
| `[dictation] spoken_punctuation` | `true` | Spoken punctuation becomes marks. |
| `[dictation] protect_tokens` | `true` | File names, paths, URLs, addresses, versions and dotted identifiers pass through untouched. |
| `[dictation] max_duration_seconds` | `300` | The longest take. |
| `[dictation] silence_dbfs` | `-50.0` | Under this level, over the loudest 30 ms, the take is silence. |
| `[dictation] stop_phrase` | `""` | Said last in a hands-free take, finishes it and is left out ([Say it to finish](#say-it-to-finish)). Empty is off. |
| `[dictation] clipboard_phrase` | `""` | Replaced by the clipboard's text as the take is inserted ([Paste the clipboard by name](#paste-the-clipboard-by-name)). Empty is off. |
| `[history] keep_audio` | `true` | Keep the take with the stored item. |
| `[dictation] join_continuations` | `true` | A take into the window the previous one landed in, within 30 s and with no input in between, continues it ([docs/insertion.md](insertion.md#consecutive-dictations-join)). |
| `[audio] input_device` | `""` | A pinned PipeWire node; empty follows the default. |
| `[audio] keep_microphone_ready` | `false` | Keep the microphone open while idle so a take starts 450 ms before the press; the microphone indicator stays lit ([Keeping the microphone ready](#keeping-the-microphone-ready)). |
| `[audio] while_dictating` | `"nothing"` | What a take does to playing media (see [Media while dictating](#media-while-dictating)). |

If your `config.toml` still sets `[dictation] silence_peak_threshold`, it keeps loading and the daemon ignores that value, because `silence_dbfs` replaced it ([ADR 0081](adr/0081-a-dictation-take-passes-a-speech-gate-and-its-text-passes-output-guards.md)). Delete the line when convenient. Its value does not carry over, since the old key measured the single loudest sample and `silence_dbfs` measures the loudest 30 ms window in dBFS; [docs/config.md](config.md) has the full migration note.

## Media while dictating

`[audio] while_dictating` decides what a dictation does to playing music or video ([ADR 0091](adr/0091-delivery-restores-the-whole-clipboard-joins-continuations-and-ducks-media.md)):

| Value | While the take records | After it |
|---|---|---|
| `"nothing"` | Media plays on. | Nothing. |
| `"pause"` | The playing MPRIS players pause. | The players Dettivo paused resume. |
| `"duck"` | The default output falls to 20 % volume along a smoothstep curve in steps of at most 4 points, about 0.75 s from 80 %; a quieter output stays as it is. | The volume rises back the same way. |
| `"mute"` | The default output mutes. | It unmutes. |

Media changes only once a take has recorded for 300 ms, the hold key's minimum hold, so a tap never touches it, whether the hold key throws it away or it is stopped and transcribed. Dettivo puts back only what it changed, also when a `wpctl` call fails partway through the duck. When you change the volume during the duck ramp or its rise back, the ramp stops, nothing is put back over your volume, and a step already on its way moves it by at most 4 points; a volume or a mute you set during the take stays after it. One case remains: `wpctl` reads and sets the volume inside one call, and PipeWire offers no compare-and-set, so a volume you set during the few milliseconds of that call can be replaced by the ramp. Short steps keep that window small. The volume goes through `wpctl` on `@DEFAULT_AUDIO_SINK@`, the pause through MPRIS on the session bus, all on a thread of its own, so the microphone never waits for it. Nothing changes while a meeting captures, so a dictation during a meeting never mutes or ducks the call its system track records, and a take's end waits until media is back before its slot frees. Dettivo changes and restores the sink that was the default when the take started, so switching outputs mid-take leaves the new one alone, and volumes move in hundredths, the precision `wpctl` reports, so a change of one point is yours and stays. `[hotkeys] pause_media = true` with `while_dictating` left at `"nothing"` reads as `"pause"`.

## Testing without a microphone

`DETTIVO_MOCK_MIC=<file.wav>` (with `DETTIVO_QA_MODE=1`, since every QA hook needs QA mode) makes every session capture the fixture instead of PipeWire, at real time, through the same event stream; the daemon's dictation tests dictate `jfk.wav` through the real Whisper engine this way, and the QA rig sets it for drives.
