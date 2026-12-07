# 0111. A speech model brings the cleanup model, and Settings / Polish shows it

Status: Accepted 2026-12-07, amends 0110

## What this gives you

A new install gets Polish's cleanup model with its speech model, with no extra step in first run. An existing install sees the model's state in one row of Settings / Polish, fetches it with one click, and can switch back to the rules only. `dettivo doctor` names the command that fetches it.

## Situation

ADR 0110 made Polish the default mode and ran the cleanup tagger only once someone fetched `cleanup/dettivo-cleanup-v1` (67 MB) by hand: nothing downloaded it, nothing in the app showed it, and `[polish] cleanup_model` had no editor. Most installs would therefore polish with the rules, though the key named the model.

The voice gate's model already set the pattern: `speech.models.download` for a speech model queues `whisper/silero-vad` behind it (fn-79), and the first-run picker hides it. Two other ways were on the table. Bundling the weights in the package would grow every install by 67 MB, including installs that never polish. A fourth first-run step would ask a question with one sensible answer. Settings / Polish is already dense (four groups, about twenty rows), so a new section there would add noise; Settings / Models lists the models a person picks between, and the cleanup model is not one of those choices.

## Decision

- **A speech model brings the cleanup model.** `speech.models.download` for a model of kind `stt` also requests the model `[polish] cleanup_model` names, after the voice gate's model, with the same helper. An empty key queues nothing, a model on disk or under way is left alone, and a refusal is logged without failing the speech model's download. With `[models] max_concurrent_downloads = 1`, the default, the speech model downloads first and the companions follow; with more slots they can run beside it.
- **No weights in the package.** The model stays a catalogue model under `<models>/cleanup/`, verified by SHA-256 like every other.
- **First run gains a sentence, not a step.** The Models step's caption before a download reads "The voice gate and Polish's cleanup model come with it.", or names the voice gate alone when the key is empty. The speech picker skips kind `cleanup`, as it skips `vad`.
- **One row in Settings / Polish, under the dictation mode.** `Cleanup model` shows the state in its caption, one action while the model is not on disk (`Download · <size>`; `Cancel` while it runs or, once asked for here, waits for a download slot, which the daemon reports by what is on disk, so a resume or retry waits the same way; a reconnect forgets the wait, since a restarted daemon keeps no queue; `Resume`; `Retry`; none for an id the catalogue does not list, which the caption names), a `Ready · <size>` chip once it is, and a switch: off writes `[polish] cleanup_model = ""`, on restores the key's default. The size is the catalogue's download size, shown with the Models table's helper. The row stays at full strength in every mode; Settings / Models does not list the model. `polish.cleanup_model` moves from the keys without an editor to the Polish route.
- **The mode row says what each mode does.** The segments stay `Raw`, `Polish`, `Enhanced`; the hint follows the selection and names Polish as recommended.
- **`dettivo doctor` reports the model.** A `cleanup` line gives the configured model and its readiness, the fetch command while a downloadable model is missing, partial or quarantined (an id outside the plain spelling is quoted for the shell), `unknown` when the daemon gives no answer, a note when the catalogue does not list the id, and `off` for an empty key. The line never marks the report unhealthy, because Polish works without the model.

## Consequences

- A first download of a speech model fetches up to 67 MB more, after the speech model and the voice gate's model when one download runs at a time. Continue in first run waits for the speech model alone, so the cleanup model can still be arriving when the first take runs; that take polishes with the rules.
- An install that fetched its speech model before this change gets the cleanup model only from the Polish row, `dettivo speech download` or `dettivo doctor`'s command; nothing downloads it on start.
- The row reads the model through `speech.models.status` with `provider = "cleanup"`, which returns the rows of a downloadable provider the request names, and follows the `model.download` events.
- ADR 0110's consequence "Nothing downloads the model on its own" now reads as amended here.
