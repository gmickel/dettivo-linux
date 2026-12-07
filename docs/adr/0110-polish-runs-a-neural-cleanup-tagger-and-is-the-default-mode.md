# 0110. Polish runs a neural cleanup tagger and is the default mode

Status: Accepted 2026-12-07, amends 0003 and 0023; amended by 0111

## What this gives you

A dictation comes back cleaned by default: fillers, openers, stutters and self-corrections ("Tuesday, actually no, Wednesday") are gone, punctuation and capitals are restored, in English, German, French, Spanish, Italian, Portuguese and Dutch, and numbers, times, units and addresses spoken in English or German are written out. A 61 MB tagger does this on the CPU of your machine in tens of milliseconds, and Polish falls back to its rules whenever the tagger is not there, so `deterministic_polish` always answers.

## Situation

The three modes kept their places: `raw`, `deterministic_polish` (alias `polish`) and `enhanced` (ADR 0023). The rule pass behind `deterministic_polish` removes a fixed list of filler words and adds a capital and a final mark. It cannot see a restart, a self-correction, a sentence boundary in the middle of a take or a spoken number. `enhanced` can, through a language model of several gigabytes that takes seconds per take and may rewrite what was said. `raw` was the default, so most takes were inserted uncleaned.

A cleanup tagger was trained for this gap and published as `dettivo-cleanup-v1` (Hugging Face `guiltylemon/dettivo-cleanup-tagger`, revision `414a485`, MIT, fine-tuned from `jhu-clsp/mmBERT-small`). It is a sequence tagger, so it can delete, punctuate and recase dictated words but cannot invent any. Four heads read each word: a 15-tag action CRF (keep, opener, filler, restart, reparandum with its cue), a pair-punctuation head over neighbouring survivors, a case head and a written-form head. The INT8 export is 64.3 MB on disk. Its reference decoder, safety kernel and 99-case safety and cleanup suite (seven languages) came with it, and the export passes all 99 cases with no serious failure.

The ONNX Runtime 1.27.1 library is already installed beside the engines for `dettivo-engine-diarize` (ADR 0035).

## Decision

- **Polish runs the tagger, in place.** `deterministic_polish` sends the take through the tagger and keeps the rule pass as the fallback. There is no fourth mode and no new IPC method or field. Deletions follow the `removeFillers` transform. Punctuation, case and written forms follow `smartPunctuation`, so the `code` preset gets deletions only. `fixGrammar`, the style and the preset's post-processors run over the tagger's text as they run over the rules'. Enhanced's baseline and fallback are this Polish result.
- **The mode is the default.** `[dictation] mode` defaults to `deterministic_polish`. A file or request that names `raw` or `enhanced` keeps it, `transcripts.import` still defaults to `raw`, and every spelling the contract accepted still parses.
- **Its own engine process.** `dettivo-engine-cleanup` speaks the engine protocol with one new request, `tag`: a batch of up to 200 atoms (each word with its glued punctuation) with the speech engine, language and register as conditioning. It answers 158 scores per atom, read at each atom's first token. Through the `ort` crate (2.0.0-rc.13, `load-dynamic`), it loads `libonnxruntime.so` from beside itself, `../lib/dettivo` or `/usr/lib/dettivo/engines`. The tokenizer is the `tokenizers` crate over the model's `tokenizer.json`, so token ids match the reference's. The engine runs on 4 CPU threads at most, with windows of 256 tokens that end at a sentence end where one falls in their second half. The supervisor spawns it on first need, reaps it after `[engines] stt_idle_seconds`, and warms it at a dictation's start when the configured mode is not `raw`.
- **The decoder runs in the language crate.** `dettivo_language::cleanup` holds a Rust port of the reference decoder:
  - the lossless atomizer over the raw layer's protected-span scanner;
  - the masked Viterbi and forward-backward posteriors with a 0.35 bias against deleting;
  - the safety kernel: a protected token or one of the seven languages' negations is never deleted, `no`, `nein`, `nee` and their kin go only as the cue of a repair with text after it at posterior 0.72, a span below 0.50 stays, and a decode that would delete everything deletes nothing;
  - the confidence gates on punctuation (0.80 at a deletion seam, 0.70 for a missing final mark, 0.88 elsewhere), case (0.85) and written forms (0.85);
  - the closed written-form grammar, which reads English and German words whatever the take's language (a number, time, unit or address spoken in another language stays as dictated);
  - the text rebuild.

  A protected token keeps its bytes and its case.
- **The rules answer whenever the tagger cannot.** Any of these runs the rules for that take with nothing else changing:
  - `[polish] cleanup_model` is empty;
  - the model is not downloaded or is quarantined;
  - the binary or the library is missing;
  - the engine is in its crash backoff, fails or answers late (3 s for the whole take, including the readiness checks, the checksum, the wait for the engine and its load; inside Enhanced, a quarter of `[llm] timeout_ms` when that is shorter, so the rewrite keeps the rest; an answer after it is dropped, and a take arriving while two earlier tags still wait runs its rules at once);
  - the answer covers another number of words.

  The outcome's `model` reports `cleanup:dettivo-cleanup-v1` when the tagger ran and `deterministic` when the rules did. The policy hash is unchanged.
- **A catalogue model with a key.** `cleanup/dettivo-cleanup-v1` is a three-file catalogue set: `cleanup_tagger.int8_compact.onnx`, `tokenizer.json` and `runtime_config.json`, pinned by URL revision and SHA-256. It loads as a directory and downloads with `dettivo speech download --provider cleanup --model dettivo-cleanup-v1`. `[polish] cleanup_model` names it, and an empty value turns the tagger off.

## Consequences

- **Parity with the reference is a test.** The fixtures under `crates/dettivo-language/tests/fixtures/cleanup/` hold, for the 99 cases, the tagger's rows as the reference runtime computed them and every stage the reference decoder derived from them. The Rust decoder reproduces the atoms, the action path, the keep mask, the three tag sets and the text byte for byte, and passes 99 of 99 with no serious failure. The atomizer matches on 696 texts. The ignored test `the_engine_and_decoder_reproduce_the_reference_end_to_end` runs the engine binary on the bundle: on 2026-12-07, with ONNX Runtime 1.27.1, its rows differed from the reference runtime's (1.27.0) by 0, and all 99 texts matched.
- **Five deliberate differences from the reference.** All five keep text the reference lost or changed, and no fixture case shows them:
  - a closing mark between a backticked span and text glued to it stays in the atom;
  - doubled spaces inside a protected token stay;
  - an exact repeat is never deleted when it is a protected token or a strict negation, so "Do not not ship" keeps both `not`s and "cacheKey cachekey" both tokens; a plain stutter still goes;
  - a word with a leading minus is never read as a number, so `-5` stays `-5`;
  - the number grammar reads words by position and never adds up a sequence or a range, so "one two three", "five-six" and "eins zwei drei" stay as dictated while "two thousand and twenty-four" and "zwei hundert dreißig" become `2024` and `230`.
- **Cost.** With a warm engine, one take costs one `tag` per 200 atoms. The reference measured 16 ms at 32 tokens, 28 ms at 64, 53 ms at 128 and 97 ms at 256 for the forward pass on four threads (p50). The first take after the engine was reaped also pays the load, unless the dictation's start already warmed it.
- **Download required.** A machine without the model polishes with the rules, as before. Nothing downloads the model on its own (amended by ADR 0111: a speech model's download now brings it, and Settings / Polish shows and fetches it).
- **One more engine binary.** The package installs it next to `dettivo-engine-diarize`, whose ONNX Runtime it shares. ADR 0003's list of engine processes gains `dettivo-engine-cleanup`.
