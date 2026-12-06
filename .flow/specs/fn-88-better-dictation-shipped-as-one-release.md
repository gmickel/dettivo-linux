---
id: fn-88-better-dictation-shipped-as-one-release
title: "Better dictation, shipped as one release"
after: [fn-79-clean-dictation-takes-a-real-speech, fn-80-a-fast-first-dictation-and-the-right, fn-81-catch-the-first-and-last-words-of-every, fn-82-hold-to-talk-that-survives-lost, fn-83-vocabulary-entries-with-spoken-aliases, fn-84-vocabulary-on-parakeet, fn-85-delivery-that-leaves-the-desktop-as-it, fn-86-streaming-parakeet-dictation-with-live, fn-89-whisper-vocabulary-without-false, fn-90-the-speech-check-runs-during-the-take, fn-91-dettivo-survives-a-compositor-restart]
---

# Better dictation, shipped as one release

## Goal & Context

Eight specs make dictation catch every word, run fast from the first take, honour the vocabulary on every engine, survive flaky hotkeys and leave the desktop as it found it. They ship together as one release (0.5.0), so users get one coherent upgrade and one set of notes.

The children already exist and are adopted as they are:

| Order | Spec | What it delivers |
|---|---|---|
| 1 | fn-79-clean-dictation-takes-a-real-speech | A real speech gate, VAD and engine output guards |
| 2 | fn-80-a-fast-first-dictation-and-the-right | A warm first dictation and per-language model recommendations |
| 3 | fn-82-hold-to-talk-that-survives-lost | Portal app id, robust hold-to-talk, double-tap lock, `press`/`release` verbs |
| 4 | fn-81-catch-the-first-and-last-words-of-every | Pre-roll (opt-in ring, default off), release tail, minimum hold, meeting rules |
| 5 | fn-83-vocabulary-entries-with-spoken-aliases | Vocabulary aliases and the term-recall benchmark |
| 6 | fn-85-delivery-that-leaves-the-desktop-as-it | Full clipboard restore, modifier settle, continuation joins, `stop --print`, media ducking |
| 7 | fn-84-vocabulary-on-parakeet | Vocabulary biasing on Parakeet (needs fn-83) |
| 8 | fn-86-streaming-parakeet-dictation-with-live | Streaming Parakeet, only if the measurement gate says so (needs fn-81) |

The order puts the shared foundations first: fn-79 changes the take pipeline that fn-81, fn-85 and fn-86 build on, and fn-82's `press`/`release` verbs carry the `--pressed-at` timestamp fn-81 needs. Specs with disjoint files may run in parallel.

Packaging for more distributions (fn-87) is not part of this goal or this release.

## Approach

This goal runs at full rigor, the way Dettivo was built before fast-build mode, and overrides the repository's fast-build settings (review backend `none`, `pipeline.qa` off) for every child:

- **Per child:** work (`--no-plan`, already recorded on every child) → implementation review → QA → make-pr into the integration branch → land.
- **Implementation review on every child**, on `gpt-6.1-sol` at reasoning effort `high` per `CLAUDE.md`'s model routing: review backend `codex` first, `cursor-agent` when Codex has no usage left. The review judges YAGNI and overengineering first. A child moves on only with a `SHIP` verdict. When neither subscription can reach `gpt-6.1-sol`, the goal stops with a question rather than substituting another model.
- **QA on every child**, with `/flow-next:qa` against the running app on this Omarchy desktop, scenarios derived from the child's R-IDs. A child moves on only with a `YES` ship verdict.
- **Bugs are fixed as they appear.** Every review finding, every QA P0 and P1, every CI failure and every review-bot thread on the child's pull request is fixed (or answered with a reason) on that child's branch before it lands. A QA P2 is fixed in the child unless it belongs to another child's scope, where it is logged for that child. Nothing is deferred to a later child or to the final pull request.
- **CI green on every child's pull request** into the integration branch.
- **Final gate before `main`:**
  - a whole-diff implementation review on `gpt-6.1-sol` at reasoning effort `high` (as above) over the integration branch, with its fixes pushed there;
  - a QA pass over the combined build covering every child's R-IDs together, because children touch the same take pipeline;
  - the final pull request into `main` then needs green CI and a Cursor Bugbot or GitHub Copilot review of its head with no open thread, per the repository rules.

## Acceptance

- **R1:** Every child above is closed in Flow with its own acceptance criteria met, a `SHIP` implementation-review receipt on `gpt-6.1-sol` at reasoning effort `high`, a `YES` QA receipt, no open finding from either, and its pull request merged into the integration branch with CI green. A child whose spec ends in a measurement gate or an ADR-only outcome (fn-80's idle timeout, fn-84 stage 2, fn-86's gate) counts as met when that ADR is merged.
- **R2:** `just build test lint` passes in CI on the final pull request into `main`.
- **R3:** `CHANGELOG.md` has a single `[Unreleased]` section that describes all eight changes for users, ready to become the 0.5.0 notes. The docs each child names are updated.
- **R4:** Before the final pull request opens, the whole-diff review on `gpt-6.1-sol` at reasoning effort `high` returns `SHIP` and the combined QA pass returns `YES`, both recorded on the integration branch's head.
- **R5:** The final pull request into `main` is merged by land under the invoking session's consent, after a review bot has reviewed its head and no thread is open.

## Boundaries

- No release, tag or version bump during the goal. Gordon cuts 0.5.0 once, after the final pull request merges, following `docs/RELEASING.md`.
- Nothing from fn-87 (packaging) and nothing from fn-65 (dictating during a meeting) is built here. fn-81 only fixes the rules fn-65 will build on.
- `[audio] keep_microphone_ready` ships defaulting to `false`.
- Never edit a child's acceptance criteria. A child that cannot meet one stops the goal with a question in the log.
- The repository rules in `CLAUDE.md` hold: files stay under their size limits, ADRs record every decision, config stays in `config.toml`, visual checks never become gates.

## Decision Context

- The default for the always-ready microphone is off (decided 2026-11-01): no indicator surprise on a fresh install, opt-in for people who lose first words.
- One release for all eight (decided 2026-11-01).
- Full rigor for this goal, overriding fast-build mode: implementation review and QA on every child, bugs fixed as they appear, a whole-diff review and a combined QA pass before `main` (decided 2026-11-01).

## Goal log

- 2026-11-01: goal captured from the eight dictation specs; children fn-79 to fn-86 adopted, marked ready, route `no_plan` recorded on each.
- 2026-11-01: rigor set to full (per-child gpt-6.1-sol review and QA, fix-as-found, final whole-diff review and combined QA), from Gordon's words: "QA should be on for each spec/pr, impl-review too imo, bugs fixed as they appear".

- 2026-11-01: integration line goal/fn-88-better-dictation-shipped-as-one-release opened from main 4052810; each child lands there through its own pull request, and one final pull request takes the goal to main. Review backend codex resolves to gpt-6.1-sol at high.

- 2026-11-01: fn-79 built on branch fn-79-clean-dictation-takes-a-real-speech (pushed, head 672b334), task left in_progress: the gpt-6.1-sol review fixed 3 of 4 findings, then flowctl escalated "review loop stalled (same-not-fixed-lineage)" after 4 of 8 rounds on R1's "excludes the post-release tail".
- 2026-11-01: QUESTION (blocks goal R1 through fn-79 R1): may up to one PipeWire quantum delivered after the stop request count as inside the take for R1? Options: (a) accept that tolerance and record it in an ADR, plus the two-line MockCapture stop recheck; cost one short fix commit and a human reset of the review counter; (b) add capture timestamps to Event::Pcm and drop samples stamped after the stop; cost a protocol-level change in dettivo-audio and another review round. Recommendation: (a), because the stop cue plays after the stop and cannot fall inside one quantum. Answer by editing this spec; reset the fn-79.1 review counter (human-only) so the loop can resume.
- 2026-11-01: fn-79 measured spec premise: Parakeet v3 returns nothing on some short takes with the 400 ms tail (jfk 8.50-10.48 s empty at 300/400/500/1000 ms, full at 0/100/200/700/1500 ms; v2 unaffected); the child retries unpadded on an empty padded result and a test covers the cut.
- 2026-11-01: fn-82 built on branch fn-82-hold-to-talk-that-survives-lost (pushed, head 8f885ae): task done, gpt-6.1-sol review SHIP at 164ea9d, completion review not_required. QA NO: P1 the hotkeys_hyprland drive's double tap lands about 380 ms apart (40 ms settle per key edge), outside the 300 ms window, so the drive's lock and lost-release steps never run live (fix belongs in fn-82's drive); P2 pre-existing, cause unconfirmed, a Hyprland hold release sometimes never reached the daemon (2 of 5 drive runs). R2 (GNOME/KDE rebind) has no live scenario on this Omarchy machine.
- 2026-11-01: QUESTION (blocks goal R1 through fn-82 R2): how should fn-82's R2 be proven live when this machine has no GNOME or KDE session? Options: (a) a GNOME or KDE VM or second machine for one QA pass; cost a setup session; (b) accept the unit and daemon tests in crates/dettivod/tests/hotkeys.rs as R2's evidence, recorded with its date here; cost nothing, risk an untested desktop path. Recommendation: (b) for this release, with (a) noted for the cleanup phase.
- 2026-11-01: run stopped NEEDS_HUMAN on fn-79's review escalation; fn-82's PR waits for its drive fix and the R2 answer.
- 2026-11-01: ANSWER from Gordon (2026-11-01), fn-79 R1: "a" - up to one PipeWire quantum delivered after the stop request counts as inside the take; recorded in an ADR with the MockCapture stop recheck. Gordon approved the fn-79.1 impl review counter reset ("reset approved"), done.
- 2026-11-01: ANSWER from Gordon (2026-11-01), fn-82 R2: "b" - the unit and daemon tests in crates/dettivod/tests/hotkeys.rs are R2's evidence for this release; a GNOME/KDE live pass is a cleanup-phase follow-up.
- 2026-11-01: fn-79 merged into the integration line via PR #40 (squash a457be6, head 8d22d85): impl review SHIP on gpt-6.1-sol high at 088517b, QA SHIP at 3395e8b (F1, F2 fixed in the child), three Copilot threads fixed and resolved, CI gate/smoke green. QA P2 F3 (pre-existing: `dettivo dictation stop` on a gated take answers CONFLICT instead of naming silence) is logged for fn-85, whose R4 covers stop exit codes.
- 2026-11-01: a fn-85 worker crashed the live Hyprland session (hyprctl repl calling hl.is_key_down); the desktop is in safe mode, Gordon's call. Every brief now forbids compositor IPC. Live-desktop QA (fn-82's recheck) waits for Gordon.
- 2026-11-01: QUESTION (blocks goal R1 through fn-85 R2): no source on this desktop reports held modifiers (hyprctl devices has none, hl.is_key_down crashes Hyprland, no input-group evdev access, a compositor toggle sends no release). Options: (a) a fixed settle delay after the toggle (about 250 ms) with the 2 s cap, no key-state source; (b) evdev modifier state, needs Gordon in the input group; (c) narrow R2 (Gordon edits fn-85's criteria). Recommendation: (a).
- 2026-11-01: fn-83 built, reviewed SHIP on gpt-6.1-sol high (ba8b805) and QA SHIP (188a030; QA-1..QA-6 fixed in the child, three of them pre-existing); PR #41 open into the integration line.
- 2026-11-01: fn-80 built on branch fn-80-a-fast-first-dictation-and-the-right (pushed, 7f907c9), task in_progress: review fixed 3 of 4 findings and holds R2. Measured on the RTX 4090 (Vulkan): with the driver's shader cache warm, Whisper's first take is 1.11x a warm take and Parakeet's 0.81x; on an empty shader cache (first run after install or a driver update) Whisper's first take is 2.56x (783 ms vs 306 ms), because its text-decoder shaders are built only by a take that produces words, and R1 makes the warm-up silent.
- 2026-11-01: QUESTION (blocks goal R1 through fn-80 R2): does R2's "first dictation after daemon start" include the first run after an install or a GPU driver update, when the shader cache is empty? Options: (a) no - R2 holds with a warm driver cache, and ADR 0084 records the empty-cache exception and its measurement; cost nothing more; (b) yes - warm Whisper with a short speech clip (for example the public-domain jfk.wav) instead of silence, which departs from R1's "silent warm-up" and needs Gordon to accept that departure; cost a bundled clip and another review and bench round. Recommendation: (a), because the empty-cache case happens once per install or driver update and every later daemon start meets R2.
- 2026-11-01: fn-83 merged into the integration line via PR #41 (squash 70d4c99, head a051387): four bot threads fixed and resolved, CI green. fn-84 started from 70d4c99.
- 2026-11-01: ANSWER from Gordon (2026-11-01), fn-85 R2: "a" - a fixed settle delay after the toggle (about 250 ms) with the 2 s cap; no key-state source.
- 2026-11-01: ANSWER from Gordon (2026-11-01), fn-80 R2: "a" - R2 holds with the driver's shader cache built; ADR 0084 records the empty-cache case (first run after an install or driver update) as an exception with its measurement.
- 2026-11-01: Gordon restored Hyprland ("we are back with hyprland, lets not do that again"): no agent probes the live compositor; live-desktop QA uses only the repo's documented drives.
- 2026-11-01: fn-84 built (branch fn-84-vocabulary-on-parakeet, 3c9c02e), review SHIP on gpt-6.1-sol high; R2 missed at the spec's normal boost (2.5 nats/piece: 5 of 12 missed terms recovered, target 8; strong 4.0 recovers 8; 0 false insertions and guard WER 0 at every level). Stage 2 not built (ADR 0089: missed terms sit 2.3-8.8 nats below the heard text).
- 2026-11-01: ANSWER from Gordon (2026-11-01), fn-84 R2: "go with your recommendation for now" - normal becomes 4.0 nats/piece (meets R2), the distractor set grows with near-miss names and sound-alike common words, and strong is set to the highest level among 4.0/5.0/6.0 that keeps zero false insertions and no guard WER rise on the larger set; the Approach's 2.5 is superseded, recorded in the ADR.
- 2026-11-01: fn-82 QA recheck YES at 0234f83 (P1 fixed, 5/5 hotkeys_hyprland drive runs live); fn-80 QA NO (P1: English first-run Models step overflows with five rows), fix in progress; fn-85 built, review SHIP, QA running.
- 2026-11-01: fn-84 retuned per Gordon's answer: light 2.5, normal 4.0, strong 5.0 nats/piece on a 47-clip set (25 distractors); normal recovers 8 of 12 missed terms with 0 false insertions and guard WER 0; 6.0 rejected (one false insertion). Review SHIP at 54945dc; QA running.
- 2026-11-01: fn-80 QA SHIP at 571a8d3 after two first-run layout fixes (P1 overflow, P2 focus reveal), review SHIP at ed945be; PR opening.
- 2026-11-01: ANSWER from Gordon (2026-11-01), fn-85 R3: "Accept tests" - the join unit and daemon tests are R3's evidence for this release (no compositor with ext_idle_notifier_v1 v2 is available for QA here); a live check is a cleanup-phase follow-up.
- 2026-11-01: ANSWER from Gordon (2026-11-01), fn-85 R5: "Allow one step" - a user volume change mid-ramp stops the duck and is never restored over, but may shift by at most one ramp step (0.04); PipeWire/wpctl has no compare-and-set. Recorded in ADR 0091.
- 2026-11-01: ANSWER from Gordon (2026-11-01), fn-85 R5 corrected: "Accept, 0.04 steps" - every duck and restore step moves at most 0.04 (the duck takes about 0.5 s); a change Dettivo sees stops the duck, is never restored over and shifts at most 0.04; a change landing inside one wpctl call can still be lost (no compare-and-set). The earlier "read back after each step" plan could not detect that case and was dropped.
- 2026-11-01: fn-80 PR #43 and fn-82 PR #42 open into the integration line. fn-84 QA SHIP with a P2: the bench fed clips unpadded while dictation pads Parakeet takes, so normal recovered 7 of 12 on the real path; the bench is being fixed to pad as dictation does and re-measured.
- 2026-11-01: GUIDANCE from Gordon (2026-11-01): "just make sure everything we do leads to best-in-class performance". Every measured choice reports the best safe level and its margin, reviews and QA judge against best-in-class rather than the threshold alone, and benchmarks measure the real user path.
- 2026-11-02: ANSWER from Gordon (2026-11-02), fn-84 levels: "normal 5.0" - light 4.0, normal 5.0, strong 6.0 nats/piece from the padded measurement (normal recovers 10 of 12 missed terms, 0 false insertions; margins 0.57/piece above the last Hyprland clip and 1.41/piece below the 'hyper landing' distractor). fn-84 review SHIP at 9e27d49; QA recheck running.
- 2026-11-02: fn-80 PR #43 CI failed (two dictation tests timed out on the CPU-only runner, likely the 30 s warm-up delaying the first take); fix in progress. fn-82 PR #42: ten bot threads fixed (arrival-timed hold edges, generated desktop entry retired when a packaged one exists). fn-85 PR #44 open.
- 2026-11-02: CHILD ADDED by Gordon (2026-11-02, "a"): fn-89-whisper-vocabulary-without-false - Whisper with the vocabulary on writes listed terms into 2-3 benchmark clips where nobody said them; fn-89 adds an echo-shape check and a token-confidence check after decoding so a listed term must earn its place, targeting zero false insertions with recall held. Depends on fn-84 (the enlarged, padded benchmark). The goal's criteria are unchanged; Gordon's decision brings fn-89 under R1's per-child bar and into the 0.5.0 notes.
- 2026-11-02: fn-82 merged via PR #42 (squash a077698), fn-80 via PR #43 (squash a737dfb; CPU loads no longer warm up after the CI regression), fn-85 via PR #44 (squash 159d98c; nine bot threads fixed incl. X11 clipboard snapshot correctness). fn-84 QA SHIP at f83a4be (possessive fix). fn-81 QA found two P1s (Omarchy lock left the ready microphone open; no capture after a PipeWire restart) and two P2s; all fixed (Hyprland lock-notify, PipeWire reconnect, dictation pause/resume), review SHIP; QA recheck next.
- 2026-11-02: fn-86 measurement gate (ADR 0094): release-to-text on Vulkan is 683 ms p50 at 60 s and 1,157 ms at 120 s without streaming; parakeet.cpp cannot stream the v2/v3/Ultra models. ANSWER from Gordon (2026-11-02): "Close + VAD during take" - fn-86 closes with ADR 0094 (counts as met when merged) and a new child fn-90-the-speech-check-runs-during-the-take moves the Silero check off the release path and fixes first-take-after-idle stalls; depends on fn-81.
- 2026-11-02: fn-86 closed with ADR 0094 accepted (task done, review SHIP; PR follows fn-81). fn-81 QA SHIP at 2ffa3c2 after fixing two P1s and three P2s in the child (incl. a startup lock race on both lock sources); PR opening. fn-84 PR #45 open. fn-89 built: Whisper with the vocabulary on writes 0 false insertions (was 4) at 10/15 recall, review SHIP; QA next. fn-90 started on fn-81's head.
- 2026-11-02: CHILD ADDED by Gordon (2026-11-02, "fold it in yes"): fn-91-dettivo-survives-a-compositor-restart - after the 2026-11-01 Hyprland watchdog restart Gordon's installed daemon (and the systemd user environment) kept the dead HYPRLAND_INSTANCE_SIGNATURE, so every take went to the clipboard even after a service restart; fn-91 makes the focus probe, virtual keyboard, lock-notify watcher and portal session find the live compositor and reconnect. Depends on fn-81.
- 2026-11-02: ANSWER from Gordon (2026-11-02), fn-89 lone names: "Add a sound check" - a lone unsure listed name stays when the prompt-free decode sounds like it (alike >= 0.6); measured 6/10 lone names with 0/10 sound-alikes on three renderings, 0 false insertions, recall 10/15.
- 2026-11-02: every child merged into the integration line: fn-82 #42, fn-80 #43, fn-85 #44, fn-84 #45, fn-81 #46, fn-91 #48, fn-90 #50, fn-86 #47 (with four test deflakes), fn-89 #49; head 0f10a25. Each child closed with a SHIP review on gpt-6.1-sol high, a YES QA receipt (fn-86: ADR outcome, no QA), CI green and every bot thread fixed or answered. CI's gate timeout is now 90 minutes; CI tracks the latest Rust (clippy 1.99 added a lint twice during the goal). Next: changelog tidy, whole-diff review, combined QA, final pull request.
- 2026-11-02: final stage. Changelog has one [Unreleased] section for 0.5.0 (f157813). Whole-diff review on gpt-6.1-sol high found ten issues across the children's interactions; nine fixed with tests (237b8a2..9f9940a: FIFO hold edges, ready ring after a meeting, taps held back from the speech check, X11 large clipboard restore, bounded daemon shutdown, Parakeet marked terms, Wayland restore marker, CLI press timestamps, mic closed on compositor restart), one withdrawn. Full `just build test lint` green at 9f9940a.
- 2026-11-02: ANSWER from Gordon (2026-11-02), fn-85 R3 residual: "Accept the residual" - one keystroke within 300 ms of the start key with under 100 ms of quiet before it can still join, because the input-idle signal cannot tell keys apart; recorded in ADR 0091 (4817e2b). Whole-diff review SHIP at d348434.
- 2026-11-02: combined QA YES at 9f9940a code (receipt ade7436): every child's R-IDs checked together on stand-in compositor and portal with fixture audio; 120 s Parakeet take 765 ms p50 release-to-text; one pre-existing P2 (Whisper capitalises a word next to a vocabulary term, no false insertion) filed in memory. Next: final pull request into main.
- 2026-11-02: final pull request opened into main: https://github.com/gmickel/dettivo-linux/pull/51 (ready, not draft; no open items). Landing under the run's --until=merge consent.
