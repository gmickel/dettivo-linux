# 0109. Meetings auto-detect calls from PipeWire microphone streams and browser context

Date: 2026-12-07
Status: Accepted (amends 0027)

## What this gives you

Dettivo watches external applications actively capturing from a microphone and detects calls automatically, publishing `meeting.call_detected` offers (or starting automatically once meeting disclosure is acknowledged) and stopping auto-tracked recordings once the call hangs up.

## Context

Meetings required manual start (`dettivo meetings start`) and manual stop (`dettivo meetings stop`). Calls are easy to forget to record at the start and easy to leave recording long after hang-up. At the same time, Dettivo must never silently record a call before the one-time recording disclosure is acknowledged, must never integrate with or control call apps, and must keep core call-lifecycle logic reusable across platforms.

## Decision

- **Passive PipeWire stream observation in `dettivo-audio`.** `Graph` binds `NodeListener` proxies for qualifying `Stream/Input/Audio` nodes and tracks `ObjectType::Link` edges in the PipeWire registry (`application.name`, `application.process.binary`, `application.process.id`, `node.name`), reporting only streams in `NodeState::Running` linked to a non-monitor source, skipping explicit `stream.capture.sink = true` captures, and excluding Dettivo's own PID and `dettivo*` stream names. `AudioService::active_mic_apps` exposes a snapshot to the daemon.
- **Platform-agnostic `CallDetector` in `dettivo-meeting`.** `CallDetector` is a pure state machine over `(Instant, &[MicActivity], Option<&str> /* browser_host */)`:
  - Known desktop call apps (`zoom`, `teams`, `slack`, `discord`, `tuple`, `signal`, `element`) and known web meeting hosts (`meet.google.com`, `teams.microsoft.com`, `app.zoom.us`, `gather.town`, `discord.com`) trigger after 2 s of sustained microphone capture.
  - Unknown browser tabs holding the microphone trigger after 20 s to avoid false offers on brief voice notes.
  - Brief microphone dropouts (up to 2 s) do not reset detection, while dispatch requires the app to be actively capturing on the trigger tick. A dismissed offer snoozes that call until its app has been continuously off the microphone for 60 s.
  - Browser calls stay tracked by their browser microphone stream after the user focuses another window, so alt-tabbing to notes never ends a call prematurely.
- **Configuration and disclosure gate (`[meetings.auto]`).** `mode` defaults to `"offer"`, `end_grace_seconds` defaults to `30`, and `apps` accepts per-app or per-host overrides (`"off"`, `"offer"`, `"auto"`). Under `"offer"`, the daemon publishes `meeting.call_detected` (`offer_id`, `app_name`, `inferred_title`, `browser_host`, `downgraded_from_auto`) for CLI, bar, OSD, or script subscribers. Under `"auto"`, the daemon starts a meeting only when `acknowledgements.meeting_disclosure` is already recorded; otherwise it downgrades to `"offer"` and never records silently.
- **Lifecycle end, privacy, and CLI/IPC.** Auto-started and offer-started meetings stop automatically (validated by meeting id under the session lock) once their call app leaves the microphone for `end_grace_seconds`, publishing `meeting.call_ended`. Turning call detection `"off"` stops tracking without stopping a live recording. Manually started meetings with no active offer are not auto-stopped. `meetings.dismiss` (`dettivo meetings dismiss <offer-id>`) dismisses an active offer, and `meetings.auto.status` feeds `dettivo meetings status` and `dettivo doctor` (with `active_offer` redacted from `system.diagnostics`).

## Consequences

- `CallDetector` has zero Linux or PipeWire dependencies and can be driven by Core Audio or WASAPI mic-activity feeds on other platforms.
- The background watcher probes the focused browser URL via AT-SPI only while a browser holds a PipeWire microphone stream, avoiding unnecessary accessibility bus queries when idle.
- Changing `[meetings.auto] mode` to `"off"` disables detection immediately without restarting the daemon.
