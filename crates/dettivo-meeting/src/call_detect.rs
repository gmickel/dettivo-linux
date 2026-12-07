//! Platform-agnostic call detection and lifecycle state machine.
//!
//! Combines external microphone activity with optional focused browser host
//! context to detect calls, issue recording offers or disclosure-gated
//! auto-starts, snooze dismissed calls, and emit `CallEnded` once an active
//! call leaves the microphone for the configured grace period.

use std::collections::HashMap;
use std::time::{Duration, Instant};

pub use crate::call_classify::{
    ActiveOffer, AutoMode, CallDetectConfig, CallEvent, MicActivity, browser_matches_window,
    is_browser_activity,
};
use crate::call_classify::{
    StreamMatch, classify_activity, effective_mode_for_key, is_self_activity,
    lookup_override_owned, stream_match_for_key, stream_present,
};

/// Sustained mic capture required before triggering for a known desktop call
/// app or known web meeting host.
pub const KNOWN_TRIGGER: Duration = Duration::from_secs(2);

/// Sustained mic capture required before triggering for an unknown browser tab.
pub const UNKNOWN_BROWSER_TRIGGER: Duration = Duration::from_secs(20);

/// Maximum brief microphone dropout that does not reset an active candidate.
pub const DROPOUT_GRACE: Duration = Duration::from_secs(2);

/// Continuous time off the microphone required before a dismissed call can
/// trigger a fresh offer.
pub const SNOOZE_RESET: Duration = Duration::from_secs(60);

/// Default grace period after a call app leaves the microphone before ending
/// an auto-detected meeting.
pub const DEFAULT_END_GRACE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
struct Candidate {
    app_key: String,
    app_name: String,
    inferred_title: String,
    browser_host: Option<String>,
    stream: StreamMatch,
    trigger: Duration,
    mode: AutoMode,
    override_keys: Vec<String>,
    requires_override: bool,
    first_seen: Instant,
    last_seen: Instant,
}

#[derive(Debug, Clone)]
struct PendingAutoStart {
    app_key: String,
    stream: StreamMatch,
    override_keys: Vec<String>,
    requires_override: bool,
}

#[derive(Debug, Clone)]
struct Snooze {
    stream: StreamMatch,
    off_mic_since: Option<Instant>,
}

#[derive(Debug, Clone)]
struct LiveOffer {
    offer: ActiveOffer,
    stream: StreamMatch,
    off_mic_since: Option<Instant>,
}

/// An active offer claimed by `meetings.start` before capture begins so a
/// concurrent detector tick cannot clear it before the meeting id is bound.
#[derive(Debug, Clone)]
pub struct PendingOffer {
    live: LiveOffer,
}

#[derive(Debug, Clone)]
struct TrackedMeeting {
    meeting_id: String,
    app_key: String,
    app_name: String,
    stream: StreamMatch,
    off_mic_since: Option<Instant>,
}

/// Stateful, OS-agnostic call detector driven by periodic ticks.
pub struct CallDetector {
    self_pid: u32,
    next_offer: u64,
    candidates: HashMap<StreamMatch, Candidate>,
    snoozed: HashMap<String, Snooze>,
    active_offer: Option<LiveOffer>,
    last_auto_start: Option<PendingAutoStart>,
    tracked: Option<TrackedMeeting>,
}

impl CallDetector {
    /// Creates a new detector that ignores streams owned by `self_pid` or
    /// named `dettivo*`.
    pub fn new(self_pid: u32) -> Self {
        Self {
            self_pid,
            next_offer: 1,
            candidates: HashMap::new(),
            snoozed: HashMap::new(),
            active_offer: None,
            last_auto_start: None,
            tracked: None,
        }
    }

    /// The currently active call offer, if any.
    pub fn active_offer(&self) -> Option<ActiveOffer> {
        self.active_offer.as_ref().map(|o| o.offer.clone())
    }

    /// Dismisses an active offer by id and snoozes that call until its app has
    /// been off the microphone for [`SNOOZE_RESET`].
    pub fn dismiss(&mut self, offer_id: &str, now: Instant) -> bool {
        let Some(live) = self.active_offer.as_ref() else {
            return false;
        };
        if live.offer.offer_id != offer_id {
            return false;
        }
        let live = self.active_offer.take().unwrap();
        self.snoozed.insert(
            live.offer.app_key,
            Snooze {
                stream: live.stream,
                off_mic_since: live.off_mic_since.or(Some(now)),
            },
        );
        true
    }

    /// Re-evaluates whether the pending auto-start is still `Auto` under `config`.
    pub fn allows_auto_start(
        &self,
        app_key: &str,
        browser_host: Option<&str>,
        config: &CallDetectConfig,
    ) -> bool {
        if let Some(p) = self
            .last_auto_start
            .as_ref()
            .filter(|p| p.app_key == app_key)
        {
            let fallback = if p.requires_override {
                AutoMode::Off
            } else {
                config.mode
            };
            return lookup_override_owned(config, &p.override_keys).unwrap_or(fallback)
                == AutoMode::Auto;
        }
        let stream = stream_match_for_key(app_key);
        effective_mode_for_key(app_key, browser_host, &stream, config) == AutoMode::Auto
    }

    /// Binds a running meeting to a detected call so [`Self::tick`] emits
    /// [`CallEvent::CallEnded`] once its app leaves the mic for `end_grace`.
    pub fn track_meeting(&mut self, meeting_id: String, app_key: &str, app_name: String) {
        let stream = self
            .last_auto_start
            .take()
            .filter(|p| p.app_key == app_key)
            .map(|p| p.stream)
            .or_else(|| {
                self.active_offer
                    .take()
                    .filter(|o| o.offer.app_key == app_key)
                    .map(|o| o.stream)
            })
            .or_else(|| {
                self.candidates
                    .values()
                    .find(|c| c.app_key == app_key)
                    .map(|c| c.stream.clone())
            })
            .unwrap_or_else(|| stream_match_for_key(app_key));
        self.candidates.retain(|s, _| s != &stream);
        self.tracked = Some(TrackedMeeting {
            meeting_id,
            app_key: app_key.to_string(),
            app_name,
            stream,
            off_mic_since: None,
        });
    }

    /// Claims the currently open offer before starting a meeting so a
    /// concurrent watcher tick cannot clear it before capture opens.
    pub fn claim_active_offer(&mut self) -> Option<PendingOffer> {
        self.active_offer.take().map(|live| PendingOffer { live })
    }

    /// Binds a previously claimed offer to a successfully started meeting.
    pub fn bind_claimed_offer(&mut self, pending: PendingOffer, meeting_id: String) {
        let live = pending.live;
        self.candidates.retain(|s, _| s != &live.stream);
        self.tracked = Some(TrackedMeeting {
            meeting_id,
            app_key: live.offer.app_key,
            app_name: live.offer.app_name,
            stream: live.stream,
            off_mic_since: None,
        });
    }

    /// Restores a claimed offer when `meetings.start` fails or is refused.
    pub fn restore_claimed_offer(&mut self, pending: PendingOffer) {
        if self.active_offer.is_none() {
            self.active_offer = Some(pending.live);
        }
    }

    /// Clears pending offers/tracking when detection is disabled without
    /// advancing snooze absence timers.
    pub fn disable(&mut self) {
        self.candidates.clear();
        self.active_offer = None;
        self.tracked = None;
        for snooze in self.snoozed.values_mut() {
            snooze.off_mic_since = None;
        }
    }

    /// Clears tracking after a manual stop/cancel and snoozes that call.
    pub fn meeting_ended_externally(&mut self, now: Instant) {
        if let Some(tracked) = self.tracked.take() {
            self.snoozed.insert(
                tracked.app_key,
                Snooze {
                    stream: tracked.stream,
                    off_mic_since: tracked.off_mic_since.or(Some(now)),
                },
            );
        }
    }

    /// Advances the state machine to `now`.
    pub fn tick(
        &mut self,
        now: Instant,
        apps: &[MicActivity],
        browser_host: Option<&str>,
        active_meeting: bool,
        config: &CallDetectConfig,
        disclosure_acknowledged: bool,
    ) -> Vec<CallEvent> {
        let mut events = Vec::new();
        let external: Vec<&MicActivity> = apps
            .iter()
            .filter(|a| !is_self_activity(a, self.self_pid))
            .collect();

        let any_enabled =
            config.mode != AutoMode::Off || config.apps.values().any(|m| *m != AutoMode::Off);

        if !any_enabled {
            self.disable();
            return events;
        }

        // Update snoozes: check expiry before clearing off_mic_since so an app
        // returning on the exact 60 s boundary does not stay snoozed.
        self.snoozed.retain(|_, snooze| {
            if snooze
                .off_mic_since
                .is_some_and(|s| now.saturating_duration_since(s) >= SNOOZE_RESET)
            {
                return false;
            }
            if stream_present(&snooze.stream, &external) {
                snooze.off_mic_since = None;
            } else {
                snooze.off_mic_since.get_or_insert(now);
            }
            true
        });

        // Track an active auto/offer-started meeting for auto-end. If the
        // tracked app's effective mode was turned off, disarm without stopping.
        if !active_meeting {
            if self.tracked.is_some() {
                self.meeting_ended_externally(now);
            }
        } else if let Some(tracked) = self.tracked.as_mut() {
            if effective_mode_for_key(&tracked.app_key, None, &tracked.stream, config)
                == AutoMode::Off
            {
                self.tracked = None;
            } else if stream_present(&tracked.stream, &external) {
                tracked.off_mic_since = None;
            } else {
                let since = *tracked.off_mic_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= config.end_grace {
                    let ended = self.tracked.take().unwrap();
                    events.push(CallEvent::CallEnded {
                        meeting_id: ended.meeting_id,
                        app_key: ended.app_key,
                        app_name: ended.app_name,
                    });
                }
            }
        }

        // Expire an open offer if its call app has been off-mic for end_grace,
        // or clear it if a meeting started while the offer was open.
        if active_meeting {
            self.active_offer = None;
        } else if let Some(live) = self.active_offer.as_mut() {
            if stream_present(&live.stream, &external) {
                live.off_mic_since = None;
            } else {
                let since = *live.off_mic_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= config.end_grace {
                    let expired = self.active_offer.take().unwrap();
                    events.push(CallEvent::OfferExpired {
                        offer_id: expired.offer.offer_id,
                        app_name: expired.offer.app_name,
                    });
                }
            }
        }

        if active_meeting || self.active_offer.is_some() {
            return events;
        }

        // Drop candidates whose app is present now but turned off via override.
        self.candidates.retain(|stream, _| {
            !stream_present(stream, &external)
                || external.iter().any(|app| {
                    classify_activity(app, browser_host, config)
                        .is_some_and(|c| &c.stream == stream)
                })
        });

        // Observe currently active streams and update candidates.
        for app in &external {
            let Some(info) = classify_activity(app, browser_host, config) else {
                continue;
            };
            if self.is_snoozed(&info.app_key, &info.stream) {
                continue;
            }
            match self.candidates.get_mut(&info.stream) {
                Some(existing) => {
                    existing.last_seen = now;
                    let host_changed = existing.browser_host.is_some()
                        && info.browser_host.is_some()
                        && existing.browser_host != info.browser_host;
                    let host_learned =
                        existing.browser_host.is_none() && info.browser_host.is_some();
                    if host_changed || host_learned || info.trigger < existing.trigger {
                        existing.app_key = info.app_key;
                        existing.app_name = info.app_name;
                        existing.inferred_title = info.inferred_title;
                        existing.browser_host = info.browser_host;
                        existing.trigger = info.trigger;
                        existing.mode = info.mode;
                        existing.override_keys = info.override_keys;
                        existing.requires_override = info.requires_override;
                        if host_changed {
                            existing.first_seen = now;
                        }
                    } else if existing.browser_host.is_some() && info.browser_host.is_none() {
                        let fb = if existing.requires_override {
                            AutoMode::Off
                        } else {
                            config.mode
                        };
                        existing.mode =
                            lookup_override_owned(config, &existing.override_keys).unwrap_or(fb);
                    } else {
                        existing.mode = info.mode;
                        existing.override_keys = info.override_keys;
                        existing.requires_override = info.requires_override;
                    }
                }
                None => {
                    self.candidates.insert(
                        info.stream.clone(),
                        Candidate {
                            app_key: info.app_key,
                            app_name: info.app_name,
                            inferred_title: info.inferred_title,
                            browser_host: info.browser_host,
                            stream: info.stream,
                            trigger: info.trigger,
                            mode: info.mode,
                            override_keys: info.override_keys,
                            requires_override: info.requires_override,
                            first_seen: now,
                            last_seen: now,
                        },
                    );
                }
            }
        }

        self.candidates.retain(|_, c| {
            c.mode != AutoMode::Off && now.saturating_duration_since(c.last_seen) <= DROPOUT_GRACE
        });

        // Pick the first ready candidate that is actively capturing right now
        // (preferring known apps over unknown browser tabs, then earliest first_seen).
        let ready = self
            .candidates
            .values()
            .filter(|c| {
                c.last_seen == now && now.saturating_duration_since(c.first_seen) >= c.trigger
            })
            .min_by_key(|c| (c.trigger, c.first_seen))
            .cloned();

        if let Some(winner) = ready {
            self.candidates.remove(&winner.stream);
            if winner.mode == AutoMode::Auto && disclosure_acknowledged {
                self.last_auto_start = Some(PendingAutoStart {
                    app_key: winner.app_key.clone(),
                    stream: winner.stream,
                    override_keys: winner.override_keys,
                    requires_override: winner.requires_override,
                });
                events.push(CallEvent::AutoStart {
                    app_key: winner.app_key,
                    app_name: winner.app_name,
                    inferred_title: winner.inferred_title,
                    browser_host: winner.browser_host,
                });
            } else {
                let offer_id = format!("offer_{}", self.next_offer);
                self.next_offer += 1;
                let offer = ActiveOffer {
                    offer_id,
                    app_key: winner.app_key,
                    app_name: winner.app_name,
                    inferred_title: winner.inferred_title,
                    browser_host: winner.browser_host,
                    downgraded_from_auto: winner.mode == AutoMode::Auto,
                };
                self.active_offer = Some(LiveOffer {
                    offer: offer.clone(),
                    stream: winner.stream,
                    off_mic_since: None,
                });
                events.push(CallEvent::Offer(offer));
            }
        }

        events
    }

    fn is_snoozed(&self, app_key: &str, stream: &StreamMatch) -> bool {
        self.snoozed.contains_key(app_key) || self.snoozed.values().any(|s| &s.stream == stream)
    }
}

#[cfg(test)]
#[path = "call_detect_tests.rs"]
mod tests;
