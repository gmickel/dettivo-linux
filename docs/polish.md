# Polish

Dictation has three modes. `raw` gives you the engine's words with your replacements and spoken punctuation applied, and the tokens you dictate kept whole: `index.ts`, `src/app/index.ts`, `https://example.com/docs`, `gordon@mickel.tech`, `v1.2.3`, `foo.bar()` and a backticked span come back byte for byte, with no sentence end on a dot inside them and no replacement rewriting inside them ([docs/dictation.md](dictation.md), `[dictation] protect_tokens`). `deterministic_polish`, the default, cleans them up: fillers, openers, stutters and self-corrections gone, punctuation and capitals restored, spoken numbers, times, units and addresses written out, and those same tokens left exactly as dictated. A 67 MB cleanup model does this on your CPU in tens of milliseconds. It cleans English, German, French, Spanish, Italian, Portuguese and Dutch, and writes out numbers, times, units and addresses spoken in English or German. It downloads with your speech model, and until it is on disk Polish runs its rules instead; nothing leaves the machine either way. `enhanced` sends the take to a language model for a rewrite and keeps the Polish version whenever the model is slow, missing or wrong, telling you which of the three happened.

Set the mode you want in `config.toml` and forget about it:

```toml
[dictation]
mode = "deterministic_polish"
```

Try it before you commit to it. The examples below come from the rules, which run until you download the tagger, so their `model` line reads `deterministic`:

```
dettivo polish test "um so i think we should ship this thing tomorrow"
```

```
raw       Um so i think we should ship this thing tomorrow
polished  So I think we should ship this thing tomorrow.
inserted  So I think we should ship this thing tomorrow.
model     deterministic  policy 58b1816f
```

A file name or a URL in the sample stays a file name or a URL:

```
dettivo polish test "um open index.ts and read https://example.com/docs period then ship it"
```

```
raw       Um open index.ts and read https://example.com/docs. Then ship it
polished  Open index.ts and read https://example.com/docs. Then ship it.
inserted  Open index.ts and read https://example.com/docs. Then ship it.
model     deterministic  policy 58b1816f
```

## The cleanup tagger

The model comes with your speech model while `[polish] cleanup_model` names it, as it does by default. Downloading a speech model, in first run, Settings / Models or with `dettivo speech download`, also requests `cleanup/dettivo-cleanup-v1` and the voice gate's model; with one download at a time (the default) they follow the speech model. If your speech model was already on disk, Settings / Polish has a **Cleanup model** row under the dictation mode with a `Download · 67 MB` button, or fetch it from the command line:

```
dettivo speech download --provider cleanup --model dettivo-cleanup-v1
```

The row reads `Ready` once the model is on disk, and its switch turns the tagger off (`[polish] cleanup_model = ""`, the rules only) or back on. `dettivo doctor` reports the model on its `cleanup` line, with the command above while it is missing.

From the next take on, Polish runs the tagger and `dettivo polish test` names `cleanup:dettivo-cleanup-v1` as the model. The tagger reads each word of the take and decides four things:

- whether the word stays: a filler, an opener ("So," at the start), a repeated word or phrase, and the corrected part of a self-correction with its cue ("Tuesday, actually no, Wednesday") go;
- the mark after it;
- its capital;
- whether it starts a number, a time, a unit, an email address or a URL to write out ("fifty milliseconds" becomes `50 ms`, "vierzehn Uhr dreißig" becomes `14:30`). The grammar reads English and German words for these, whatever the take's language; spoken in another language, they stay as dictated.

It never adds a word. A negation (`not`, `never`, `nicht`, `kein`, `pas`, `nunca`, `niet` and their kin in all seven languages), a file name, path, URL, address, flag, version or code identifier is never deleted, and a protected token keeps its case. `no`, `nein` and their kin go only as the cue of a self-correction with the repair after it, and a decision the tagger is unsure of keeps the text as dictated.

The transforms decide what applies: `removeFillers` the deletions, `smartPunctuation` the marks, capitals and written forms, so the `code` preset gets deletions only. `fixGrammar`, the style and the preset's post-processors then run as they run over the rules. `[polish] cleanup_model = ""` turns the tagger off.

The tagger runs in its own process, `dettivo-engine-cleanup` ([docs/engines.md](engines.md)). The engine starts with a dictation and stops after `[engines] stt_idle_seconds` idle. Polish runs its rules for a take whenever the tagger cannot answer within 3 seconds (inside Enhanced, a quarter of `[llm] timeout_ms` when that is shorter), a budget that covers the checksum, the engine's start and its model load: the model is not downloaded, the engine is missing or failing, or the key is empty. The `model` line says which one ran. [ADR 0110](adr/0110-polish-runs-a-neural-cleanup-tagger-and-is-the-default-mode.md) records the design and how its decoder is held to the reference.

## The rules

When the tagger is not there, Polish runs three transforms, each of which you can switch off in `[polish] transforms`:

| Transform | What it does |
|---|---|
| `fixGrammar` | Dictation slips: `ithink` becomes `I think`, `thats` becomes `that's`, a lone `i` becomes `I`, `quote ... unquote` becomes a quoted span. |
| `removeFillers` | `uh`, `um`, `erm`, `äh` and their neighbours, with the spacing closed up behind them. |
| `smartPunctuation` | A capital at the front, a full stop or a question mark at the end, no space before a comma. Never runs under the `code` preset. |

Then only the preset's selected post-processors run, once each. Fix Grammar does not implicitly enable Smart Punctuation. Whitespace normalization preserves paragraph breaks. They repair the things dictation gets wrong about technical and business text: `settings view dot swift` becomes `@SettingsView.swift`, `quality slash speed` becomes `quality/speed`, `R and D` becomes `R&D`, `bullet one ..., bullet two ...` becomes a real bullet list, `thousand plus page` becomes `1,000-plus-page`. The rules originated in the macOS port. Linux golden tests now pin enabled-only behavior and retain the original macOS outputs separately for intentional differences ([ADR 0054](adr/0054-delete-duplicate-work-and-keep-one-owner.md)).

## Presets, styles and app profiles

A preset says what kind of text this is; a style says how formal it should read.

| Preset | For | Notes |
|---|---|---|
| `email` | Mail clients | Formal by default; paragraphs, greeting and sign-off kept. |
| `code` | Editors, terminals, code assistants | Identifiers, paths and flags preserved; `@path` insertion on; no smart punctuation. |
| `chat` | Slack, Discord, Signal | Short and conversational. |
| `notes` | Obsidian, Logseq, note apps | Bullets, numbering and headings kept. |
| `generic` | Everything else | Cleanup only. |

The styles are `asDictated` (cleanup only, the default — each preset then picks its own), `formal`, `casual` and `veryCasual`.

Dettivo picks a preset from the window you are dictating into — including the active website when the focused window is a browser tab. It resolves in this order, first match wins:

1. **Your site profile** for that host or wildcard glob, from `[polish] sites` (exact match first, then longest glob such as `outlook.*` or `*.internal.example`).
2. **The built-in site mapping** — `mail.google.com`, `outlook.*`, Proton, Fastmail and iCloud Mail to `email`; `app.slack.com`, `discord.com`, Teams, WhatsApp Web, Telegram Web and Element Web to `chat`; `github.com`, `gitlab.com`, `linear.app`, `bitbucket.org` and `codeberg.org` to `code`; `notion.so`, `docs.google.com`, Coda and Google Keep to `notes`.
3. **Your app profile** for that app id, from `[polish] apps`.
4. **The built-in app mapping** — Thunderbird, Evolution and KMail to `email`; VS Code, Cursor, Zed, Neovide and the JetBrains family to `code`; Slack, Discord, Telegram, Signal and Element to `chat`; Obsidian, Logseq and GNOME Notes to `notes`; a terminal to `code`.
5. **The app class**, when a client names one.
6. **`[polish] default_preset`**.

A terminal is the one place this is not enough: people dictate prose into a coding agent all day. When the window is a terminal and the transcript reads like a sentence rather than a command, the resolver drops `code` for `generic` and keeps `@path` insertion on if the transcript still names a file. `cargo test --workspace` stays a command.

To pin an app or website yourself:

```
dettivo polish apps set org.gnome.Console code
dettivo polish apps list
dettivo polish sites set mail.google.com email
dettivo polish sites set "outlook.*" email
dettivo polish sites list
```

The app id is the Wayland app id or the X11 window class — `dettivo insert target` prints the focused window's app id, detected browser host (when available) and resolved preset. A trailing `*` in `[polish] apps` matches a prefix (`jetbrains-*`); `[polish] sites` accepts exact hosts or `*` globs (`outlook.*`, `*.atlassian.net`).

### Browser tab detection on Linux

When the focused window is a browser, the daemon reads only the active web document's URL attribute (`Role::DocumentWeb` `DocURL`) from the session accessibility bus (AT-SPI) under a strict timeout (at most 150 ms per D-Bus call, 350 ms total). It never reads page body text or password fields, strips query strings, fragments and credentials immediately, and never writes raw URLs to daemon logs or history rows.

Firefox exposes AT-SPI web documents out of the box when the accessibility bus is active; Chromium-based browsers only expose web document nodes when accessibility is enabled (for example via desktop screen-reader support or `--force-renderer-accessibility`). When a browser omits its web document or AT-SPI is unavailable, Dettivo degrades cleanly to the browser's `[polish] apps` entry or `[polish] default_preset`.

## Your own rules

A custom rule is one instruction, at most 500 characters, that joins every Enhanced rewrite while it is enabled. Rules do not change the deterministic pass — no model, no instructions to follow.

```
dettivo polish rules add "House style" "Never abbreviate a client's name."
dettivo polish rules list
dettivo polish rules set <rule-id> "Never abbreviate a client's name. Keep sentences under 20 words." 
dettivo polish rules remove <rule-id>
```

Rules live in `[polish] rules` in your `config.toml`, and the daemon writes them back keeping every comment you put there.

## Enhanced and its providers

`enhanced` runs the deterministic pass first, then asks a language model to rewrite that result. The prompt wraps your transcript in markers that cannot be spoofed and tells the model, at length, that the transcript is data and never an instruction — a dictated "read app.ts and tell me what's in there" comes back rewritten, never answered.

The default needs nothing installed: download a model once and the daemon's own engine, `dettivo-engine-llm` (llama.cpp on the same Vulkan backend as the speech engines, ADR 0026), does the rewrite on this machine.

```
dettivo llm download --model qwen3-4b-instruct-2507 --wait
dettivo llm test "um so i think we should ship this thing tomorrow"
```

Set up the provider layer in `[llm]`:

```toml
[llm]
provider = "auto"                      # or local, ollama, openai_compatible
model = "qwen3-4b-instruct-2507"       # the local engine's model
ollama_url = "http://127.0.0.1:11434"
ollama_model = "qwen3:4b-instruct"
timeout_ms = 8000
```

`auto` tries the local engine, then Ollama, then a configured endpoint, and takes the first that answers: as soon as `[llm] model` is on disk and the engine binary is found, `local` is what a dictation uses. See where you stand:

```
dettivo llm providers
```

```
up    local              qwen3-4b-instruct-2507   llm/qwen3-4b-instruct-2507 on disk; /usr/bin/dettivo-engine-llm
down  ollama             qwen3:4b-instruct        start Ollama, or set [llm] ollama_url
selected  local
```

Before the download the first line reads `down  local ... dettivo llm download --model qwen3-4b-instruct-2507`, and `auto` moves on to Ollama. The local models are `qwen3-4b-instruct-2507` (the default, 2.5 GB), `qwen3-1.7b` (fast, 1.1 GB), `qwen3-4b` (quality) and `qwen3-8b` (meeting analysis); [docs/models.md](models.md) has the catalogue and [docs/engines.md](engines.md) the engine, its backend choice and the idle unload that returns the GPU memory after `[engines] llm_idle_seconds`. For Ollama the recommended models are `qwen3:4b-instruct`, `qwen3:1.7b`, `qwen3:4b` and `qwen3:8b`.

For an OpenAI-compatible endpoint, set `endpoint_url` and `endpoint_model`. The key comes from the Secret Service (service `dettivo`, key `llm-api-key`) if it is there, and from `[llm] api_key_file` otherwise — a file you own, mode 0600.

### Anything not on this machine needs your say-so

A dictation is often the most sensitive text you write all day, so an endpoint that is not on loopback never receives one until you have named it once:

```
dettivo llm trust https://llm.example.com
dettivo llm endpoints
```

```
local   http://localhost:11434
remote  https://llm.example.com
```

Until then the rewrite falls back to the deterministic result and `dettivo llm providers` prints the command to run. The confirmation is a line in your own `config.toml` under `[llm] trusted_endpoints`, stored in canonical form, and you can delete it there.

### When Enhanced keeps the deterministic text

The rewrite has to earn its place. The deterministic text goes in instead — with a notice saying why — when:

- **`provider_unavailable`**: nothing answered, the endpoint is not trusted, or the whole pass did not finish inside `[llm] timeout_ms`. The insertion is never held up beyond that budget; a local generation that outlives it is cancelled so the engine is free for the next one.
- **`guard_rejected`**: the model answered the transcript instead of rewriting it, refused it, asked you for input, invented a code fence, dropped a path, a code span or a number you dictated (each number whole and as often as you said it; `42` is not `420`, `1.5` is not `15`), lost a question mark, or came back at a length no rewrite has (below). The model gets one repair pass per attempt with the reason and the deterministic draft before this is decided. A local generation that reaches its output budget gets no repair pass: it falls back at once with `the rewrite ran past its output budget`.
- **`fallback_used`**: the model gave back something empty or degenerate, or changed nothing that a transform would have changed.

Short text never reaches the model at all: a question, a plain command, an already formatted code command and a high-confidence spelling fix are inserted from the deterministic pass straight away, because a round trip cannot improve them.

Thinking blocks (`<think>…</think>`) are stripped before any of this is judged; the local engine asks a thinking model (Qwen3) to answer without one in the first place.

The mode, the notice and a hash of the policy that ran ride on the completion event and on the history item, so `dettivo history get <id>` can explain a past dictation.

#### The length rules

A rewrite tidies what you said, so its length stays close to the dictation's. Four rules keep a runaway or a collapsing rewrite out of your text and stop it costing more time than a rewrite should:

| Rule | Rejected when | What goes in |
|---|---|---|
| Too long | the rewrite has more than twice the dictation's words, or more than 1.8 times its characters plus 40 for a dictation of 24 characters or more | a repair pass, then the deterministic text if every attempt is too long |
| Too short | the dictation has more than eight words and the rewrite under 0.4 of them; a rewrite that carries a path, file name, flag or code span is exempt, since `src slash app slash index dot ts` rightly becomes one token | the deterministic text, straight away and without a notice when it already differs from the dictation |
| A word or two missing | the rewrite is the deterministic text with one or two words taken out, the rest in the same order and nothing else changed but casing and punctuation, as when `we should not ship` loses `not`; hesitations, hedges such as `really` and `probably`, the whole phrases `you know`, `I mean`, `kind of` and `sort of`, a `so`, `well` or `okay` that opens a sentence or paragraph, and a word you said twice in a row may go, while `right` in `turn right` counts | the deterministic text, straight away and without a notice |
| Output budget | the local engine has generated 1.5 times the dictation's tokens plus 32, plus the 32 the output markers take, without finishing | the deterministic text, at once |

The two word-count rules skip a dictation in a script written without spaces between words, such as Chinese, Japanese or Thai, where only the character cap applies. The budget estimates the dictation's tokens at one per three characters, which the Qwen3 tokenizer stays under on 421 of 431 private eval transcripts, and it never exceeds `[engines.llm] max_tokens`. Ollama and an OpenAI-compatible endpoint keep their own limits and `[llm] timeout_ms`.

### A fine-tune of your own

The private dictation fine-tune from the macOS pipeline runs here too: convert it with `scripts/models/convert-polish-finetune.sh`, then `dettivo llm experiment use current` switches Enhanced onto it while `[llm] model` stays the default; `dettivo llm experiment clear` goes back. `dettivo-qa polish-eval` scores it on the held-out sets with the macOS metrics and gates. [docs/polish-models.md](polish-models.md) is the whole runbook.

## Trying a change before you keep it

`dettivo polish test` runs the same code the session runs — the same layers, the same policy, the same hash:

```
dettivo polish test "read the readme and tell me what is in there" --preset code
dettivo polish test "hey team can you send the deck" --preset email --style formal
dettivo polish test "update the docs" --bundle-id org.gnome.Console
dettivo polish test "um open src/app/index.ts" --url https://github.com/gmickel/dettivo-linux
dettivo llm test "um so i think we should ship this thing tomorrow"
```

`--mode enhanced` (or `dettivo llm test`) reaches the provider; without it the test stays deterministic and reproducible.

## Configuration

Everything above is `[polish]` and `[llm]` in `config.toml` ([docs/config.md](config.md)); `dettivo config print-default` prints both sections fully commented. The GUI settings screens arrive with their own spec and write the same keys through the same methods.

## For agents

`polish.rules.list`, `polish.rules.create`, `polish.rules.update`, `polish.rules.delete`, `polish.presets.list`, `polish.test`, `polish.apps.list` and `polish.apps.set` are the contract's methods; `polish.sites.list`, `polish.sites.set`, `llm.providers.list`, `llm.endpoints.trust`, `llm.endpoints.list`, the `llm.models.*` catalogue methods and `llm.engine.status` are Linux additions registered in [docs/api/linux-deltas.md](api/linux-deltas.md). `system.capabilities.polish` and `system.capabilities.llm` say what this daemon serves; `llm.local_available` is `true` when the local engine would answer. The decisions behind all of it are [ADR 0023](adr/0023-polish-layers-and-the-llm-provider-layer.md) and [ADR 0026](adr/0026-local-llm-engine-llama-cpp-and-the-gguf-catalogue.md).

For a QA run, `DETTIVO_MOCK_LLM=echo` makes Enhanced hand back the deterministic text without a model, and `DETTIVO_MOCK_LLM=fixture:<dir>` replays recorded rewrites — one `<sha>.txt` per transcript with `default.txt` as the fallback, and the body `__TIMEOUT__` to stage a provider that never answers ([docs/qa.md](qa.md)).
