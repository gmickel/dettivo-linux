# 0106. A dictation runs beside a recording meeting and stays out of it

Status: Accepted 2026-12-07. Amends 0046 (the capture reservation now admits one meeting and one dictation) and 0092 (where a dictation beside a meeting takes its audio from).

## What this gives you

While Dettivo records a meeting you can press the dictation key and dictate a chat reply, a note or a prompt into another window. The meeting keeps recording both tracks without a gap, and by default the words you dictated never reach the meeting's transcript, speakers or analysis. When the meeting already uses the engine the dictation needs, the pill says so instead of the key doing nothing.

## Situation

- The daemon held one recording slot for dictations and meetings together. A dictation key pressed during a meeting answered `CONFLICT` `sessionActive`, logged one line and showed nothing, so dictation looked broken exactly when people sit in a call and want to type into chat or an agent.
- Engines run as one process per binary, and the supervisor serialises requests per process (0003). Dictating on Parakeet with a Whisper meeting model (0060) runs the two in separate processes; a fresh install uses Whisper for both, and a user who wants to dictate during meetings sets that up. A Whisper dictation beside a Whisper meeting, even on another Whisper model, would queue behind the meeting's live windows in one process and reload the model between them.
- The meeting's microphone track hears the user dictating. Left in, the dictated words land in the meeting's transcript and its speaker pass as if said to the call.
- A take reaches back 450 ms before the press when the always-ready microphone is open (0092, 0093), and the start itself takes time (the focus probe, the capture opening). The span to keep out of the meeting starts before the daemon can know it.
- 0092 forecast that a dictation beside a meeting would take its pre-roll from an in-memory tap on the meeting's microphone stream. A tap would couple the dictation's capture to the meeting worker's device switches and failures.
- The call itself stays the user's: they mute themselves in the call app and wear headphones, as almost everyone does in a call. Echo of the remote side in the dictation is out of scope.

## Decision

- **One meeting and one dictation.** `dictation.start`, the hold and toggle keys and the CLI admit a dictation while a meeting is active (`crates/dettivod/src/meeting_overlap.rs`), still under `Daemon::capture_start_lock`. A second dictation stays refused with `sessionActive`, and so does `meetings.start` while a dictation runs, including during its release tail and minimum hold. Two starts racing over two connections still leave at most one meeting and one dictation.
- **Separate engine processes only.** A dictation whose provider is the one the active meeting transcribes with (`Snapshot.provider`) is refused with the contract's `CONFLICT` `sessionActive` and its message, `A meeting session is active`, unchanged. Before the refusal answers, the daemon publishes a `dictation.state` pair with job id `job_dictation_refused`: `failed` with the reason `the meeting is transcribing on the <provider> engine`, then `idle`. The pill shows it as an error titled `Meeting recording`. No priority lane and no second process of the same engine exist.
- **The dictation opens its own capture.** The always-ready ring stays closed while the meeting captures, as 0092 rules, and a dictation beside a meeting opens a capture of its own for the take and closes it at the take's end. There is no pre-roll from the meeting's stream; the take starts with its own first chunk. The ring reopens once the meeting's capture ended and no dictation holds a capture.
- **`[meetings] dictation_overlap`**, frozen when the meeting starts. `exclude`, the default, keeps the dictation out of the meeting; `keep` leaves the meeting untouched.
- **The span.** At admission the daemon tells the meeting a dictation began at the press minus 450 ms (`PRE_ROLL`), before the focus probe and the capture opening. The first transition out of `recording` ends the span 50 ms after that moment (`END_MARGIN`), which is at or after the end of the release tail; the margin covers a chunk stamped up to one PipeWire quantum after its capture (0092), at quanta up to 2048 frames at 48 kHz. A tap (`reason = tap`) and a start that fails after admission discard the span. A span still open when the meeting's capture ends closes there.
- **Silence by capture time.** Under `exclude` the meeting worker holds each microphone chunk back for 1 s (`HOLDBACK`, `crates/dettivo-meeting/src/overlap.rs`), then zeroes the samples whose capture time falls in a span and writes the chunk to the take and to the live transcriber. The system track is written as before. A device switch and the end of the capture flush every held chunk into the take it belongs to.
- **The record.** Each span is journaled once it settles as `dictation_excluded` on the microphone track with `start_ms` and `end_ms` on the meeting clock, and `metadata.json` lists the spans as `dictation_spans`.
- **No cue, no media change.** While a meeting captures, `Feedback` plays no start, stop or error cue and leaves playing media alone whatever `[audio] while_dictating` says, so neither reaches the system track.

## Consequences

- Under `exclude` the meeting's microphone take and live segments trail the room by up to 1 s; its `audio.level` meter does not. The live path already lags by its window, and the finalisation reads the takes, so nothing it computes moves.
- A daemon killed mid-meeting loses the last second of microphone audio the holdback held; the checkpoint flushes what was written.
- The span covers 450 ms before the press even without a pre-roll, so a word spoken to the call in that moment is silence in the meeting. It also covers the whole release tail even when the take ended at the release (0093's silent ending), up to 200 ms more.
- A start that marked its span more than 550 ms after the press (a model hashed on first use, say) has its first chunks written before the span arrives; the take itself is unaffected.
- With Whisper selected for both dictation and meetings, dictation during a meeting stays refused. Picking Parakeet for dictation, or any provider other than the meeting's, lifts it.
- After a dictation beside a meeting, the standalone pill (`dettivo-osd`) returns to the meeting's clock once the dictation's outcome has shown. The Omarchy panel derives its pill from both states and needs no change.
- Tests: `crates/dettivo-meeting/tests/dictation_overlap.rs` pins the silenced samples to the span by capture time, the journal and `metadata.json` record, an open span closed by the stop, a tap that silences nothing and `keep`. `crates/dettivod/tests/dictation_beside_meeting.rs` runs a Parakeet dictation beside a tiny.en meeting through the daemon (the refusals meanwhile, the ring closed through it and open after the meeting, no cue, the silent span in `microphone.wav`), `keep`, and the shared-engine refusal with its notice. `crates/dettivod/tests/session_exclusion.rs` still races the two starts on one engine.
