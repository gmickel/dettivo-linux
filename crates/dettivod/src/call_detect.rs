//! Background PipeWire call detector and automatic meeting lifecycle watcher.
//!
//! Periodically inspects external microphone capture streams from
//! [`dettivo_audio::service::AudioService`], resolves the focused browser host
//! only when a browser holds the microphone, advances the platform-agnostic
//! [`CallDetector`] state machine, publishes `meeting.call_detected` and
//! `meeting.call_ended`, and starts or stops meetings when configured and
//! disclosure is acknowledged.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dettivo_core::config::AutoMode as ConfigAutoMode;
use dettivo_meeting::call_detect::{
    AutoMode, CallDetectConfig, CallDetector, CallEvent, MicActivity, PendingOffer,
    browser_matches_window, is_browser_activity,
};
use dettivo_proto::events::{MeetingCallDetectedPayload, MeetingCallEndedPayload, Topic};
use dettivo_proto::id::Id;
use dettivo_proto::methods::meetings_auto::{ActiveCallOffer, AutoDetectStatus};
use serde_json::json;

use crate::daemon::{Daemon, blocking};

/// Poll interval for the background call watcher.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Daemon-owned wrapper around [`CallDetector`].
pub struct CallDetect {
    detector: Mutex<CallDetector>,
    running: AtomicBool,
}

impl Default for CallDetect {
    fn default() -> Self {
        Self::new()
    }
}

impl CallDetect {
    /// Creates a new detector bound to this daemon's PID.
    pub fn new() -> Self {
        Self {
            detector: Mutex::new(CallDetector::new(std::process::id())),
            running: AtomicBool::new(false),
        }
    }

    /// True while the background watcher task is active.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Snapshot of call-detection configuration, disclosure gate, and any open offer.
    pub fn status(&self, daemon: &Daemon) -> AutoDetectStatus {
        let loaded = daemon.config();
        let auto = &loaded.config.meetings.auto;
        let disclosure_acknowledged = daemon.meetings().disclosure().acknowledged;
        let effective_mode = match auto.mode {
            ConfigAutoMode::Auto if !disclosure_acknowledged => ConfigAutoMode::Offer,
            other => other,
        };
        let active_offer = self
            .detector
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active_offer()
            .map(|o| ActiveCallOffer {
                offer_id: o.offer_id,
                app_name: o.app_name,
                inferred_title: o.inferred_title,
                browser_host: o.browser_host,
                downgraded_from_auto: o.downgraded_from_auto,
            });
        let pipewire_connected = daemon.audio().is_some_and(|a| a.connected());
        let any_enabled = auto.mode != ConfigAutoMode::Off
            || auto.apps.values().any(|m| *m != ConfigAutoMode::Off);
        AutoDetectStatus {
            active: self.is_running() && any_enabled && pipewire_connected,
            mode: auto.mode.as_str().to_string(),
            effective_mode: effective_mode.as_str().to_string(),
            disclosure_acknowledged,
            end_grace_seconds: auto.end_grace_seconds,
            active_offer,
        }
    }

    /// Diagnostics snapshot for `system.diagnostics` and `dettivo doctor`:
    /// omits `active_offer` so browser hostnames and call titles never leak
    /// into shareable diagnostic output.
    pub fn status_for_diagnostics(&self, daemon: &Daemon) -> AutoDetectStatus {
        let mut status = self.status(daemon);
        status.active_offer = None;
        status
    }

    /// Dismisses an open offer by id, snoozing that call until it leaves the mic.
    pub fn dismiss(&self, offer_id: &str) -> bool {
        self.detector
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .dismiss(offer_id, Instant::now())
    }

    /// Claims any open offer before `meetings.start` begins capture so a
    /// concurrent watcher tick cannot clear it before the meeting id is bound.
    pub fn claim_active_offer(&self) -> Option<PendingOffer> {
        self.detector
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .claim_active_offer()
    }

    /// Binds a claimed offer to the started meeting id.
    pub fn bind_claimed_offer(&self, pending: PendingOffer, meeting_id: &str) {
        self.detector
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .bind_claimed_offer(pending, meeting_id.to_string());
    }

    /// Restores a claimed offer if `meetings.start` failed or was refused.
    pub fn restore_claimed_offer(&self, pending: PendingOffer) {
        self.detector
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .restore_claimed_offer(pending);
    }

    /// Clears call tracking after a manual stop or cancel and snoozes the call.
    pub fn on_meeting_stopped(&self) {
        self.detector
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .meeting_ended_externally(Instant::now());
    }

    /// Advances the detector by one observation and acts on emitted events.
    pub fn step(
        &self,
        daemon: &Daemon,
        now: Instant,
        apps: &[MicActivity],
        browser_host: Option<&str>,
    ) {
        let loaded = daemon.config();
        let cfg = to_detect_config(&loaded.config.meetings.auto);
        let disclosure_acknowledged = daemon.meetings().disclosure().acknowledged;
        let events = {
            let mut det = self.detector.lock().unwrap_or_else(|p| p.into_inner());
            let active_meeting = daemon.meetings().snapshot().is_some();
            det.tick(
                now,
                apps,
                browser_host,
                active_meeting,
                &cfg,
                disclosure_acknowledged,
            )
        };
        for event in events {
            self.handle_event(daemon, event);
        }
    }

    /// Disarms tracking/offers without advancing snooze absence timers.
    pub fn disable(&self) {
        self.detector
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .disable();
    }

    fn handle_event(&self, daemon: &Daemon, event: CallEvent) {
        match event {
            CallEvent::Offer(offer) => {
                tracing::info!(
                    offer_id = %offer.offer_id,
                    app = %offer.app_name,
                    downgraded = offer.downgraded_from_auto,
                    "call detected; publishing recording offer"
                );
                daemon.bus().publish(
                    Topic::MeetingCallDetected,
                    json!(MeetingCallDetectedPayload {
                        offer_id: offer.offer_id,
                        app_name: offer.app_name,
                        inferred_title: offer.inferred_title,
                        browser_host: offer.browser_host,
                        downgraded_from_auto: offer.downgraded_from_auto,
                    }),
                );
            }
            CallEvent::AutoStart {
                app_key,
                app_name,
                inferred_title,
                browser_host,
            } => {
                let loaded = daemon.config();
                let detect_cfg = to_detect_config(&loaded.config.meetings.auto);
                let still_auto = self
                    .detector
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .allows_auto_start(&app_key, browser_host.as_deref(), &detect_cfg);
                let still_capturing = daemon
                    .audio()
                    .is_some_and(|a| !a.active_mic_apps().is_empty());
                if !still_auto || !still_capturing || !daemon.meetings().disclosure().acknowledged {
                    tracing::debug!(app = %app_name, "auto-start skipped after recheck");
                    return;
                }
                tracing::info!(app = %app_name, "call detected in auto mode; starting meeting");
                let params = json!({
                    "capture": { "microphone": true, "system_audio": true },
                    "title": inferred_title,
                });
                match crate::handlers::meetings::start(daemon, params) {
                    Ok(val) => {
                        if let Some(id) = val["ref"]["id"].as_str() {
                            self.detector
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .track_meeting(id.to_string(), &app_key, app_name);
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            app = %app_name,
                            error = %e.message,
                            "auto-start meeting refused or failed"
                        );
                    }
                }
            }
            CallEvent::OfferExpired { offer_id, app_name } => {
                tracing::debug!(offer_id = %offer_id, app = %app_name, "call offer expired");
                daemon.bus().publish(
                    Topic::MeetingCallEnded,
                    json!(MeetingCallEndedPayload {
                        meeting_id: None,
                        offer_id: Some(offer_id),
                        app_name,
                        reason: "offer_expired".into(),
                    }),
                );
            }
            CallEvent::CallEnded {
                meeting_id,
                app_name,
                ..
            } => {
                // Validate meeting_id under the session lock so a stale
                // auto-stop can never stop a replacement manual meeting.
                match daemon.meetings().stop_if(&meeting_id) {
                    Ok(Some(_)) => {
                        tracing::info!(
                            meeting_id = %meeting_id,
                            app = %app_name,
                            "call left microphone; stopped meeting"
                        );
                        daemon.bus().publish(
                            Topic::MeetingCallEnded,
                            json!(MeetingCallEndedPayload {
                                meeting_id: Id::new(meeting_id).ok(),
                                offer_id: None,
                                app_name,
                                reason: "call_left_microphone".into(),
                            }),
                        );
                    }
                    Ok(None) => {
                        tracing::debug!(
                            meeting_id = %meeting_id,
                            "call left microphone after meeting already ended"
                        );
                    }
                    Err(e) => {
                        tracing::warn!(
                            meeting_id = %meeting_id,
                            error = %e,
                            "auto-stop meeting failed"
                        );
                    }
                }
            }
        }
    }
}

fn to_detect_config(cfg: &dettivo_core::config::MeetingAuto) -> CallDetectConfig {
    let map_mode = |m: ConfigAutoMode| match m {
        ConfigAutoMode::Off => AutoMode::Off,
        ConfigAutoMode::Offer => AutoMode::Offer,
        ConfigAutoMode::Auto => AutoMode::Auto,
    };
    let apps: BTreeMap<String, AutoMode> = cfg
        .apps
        .iter()
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), map_mode(*v)))
        .collect();
    CallDetectConfig {
        mode: map_mode(cfg.mode),
        end_grace: Duration::from_secs(cfg.end_grace_seconds),
        apps,
    }
}

fn attach_focused_browser_host(daemon: &Daemon, apps: &mut [MicActivity]) {
    let settings = daemon.insert_settings();
    let Some(target) = blocking(|| {
        let session = daemon.insert.session();
        daemon.insert.probe_context(&session, &settings).target
    }) else {
        return;
    };
    let Some(host) = target.browser_host else {
        return;
    };
    for app in apps.iter_mut() {
        if browser_matches_window(app, &target.app_id, target.pid) {
            app.browser_host = Some(host.clone());
        }
    }
}

struct RunningGuard<'a>(&'a AtomicBool);
impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Runs the background PipeWire call watcher until the task is aborted.
pub async fn supervise(daemon: Arc<Daemon>) {
    daemon.call_detect().running.store(true, Ordering::SeqCst);
    let _guard = RunningGuard(&daemon.call_detect().running);
    let mut tick = tokio::time::interval(POLL_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let loaded = daemon.config();
        let auto = &loaded.config.meetings.auto;
        let any_enabled = auto.mode != ConfigAutoMode::Off
            || auto.apps.values().any(|m| *m != ConfigAutoMode::Off);
        if !any_enabled {
            daemon.call_detect().disable();
            continue;
        }
        let mut apps: Vec<MicActivity> = daemon
            .audio()
            .map(|audio| {
                audio
                    .active_mic_apps()
                    .into_iter()
                    .map(|a| MicActivity {
                        pid: a.pid,
                        app_name: a.app_name,
                        binary: a.binary,
                        browser_host: None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        if apps.iter().any(is_browser_activity) {
            attach_focused_browser_host(&daemon, &mut apps);
        }
        daemon
            .call_detect()
            .step(&daemon, Instant::now(), &apps, None);
    }
}
