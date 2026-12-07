//! What a session does to the rest of the desktop (FR-H5, FR-H6): hands
//! the take's start and end to the media service (`[audio]
//! while_dictating`, ADR 0091), and plays the start, stop and error cues.
//! Both are off by default, read at each transition, and silent while a
//! meeting captures, so neither reaches its system track. A tap puts media
//! back without a stop cue. It also tells a capturing meeting where the
//! take's span ends (`meeting_overlap`).

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use dettivo_audio::playback::{Cue, Player};
use dettivo_core::config::Loaded;
use dettivo_core::config::schema::WhileDictating;
use dettivo_meeting::overlap::DictationLink;
use dettivo_session::{State, StateChange, TAP};

use crate::media::{self, Media};

/// The service.
pub struct Feedback {
    config: Arc<RwLock<Loaded>>,
    player: Player,
    media: Media,
    meeting: DictationLink,
}

/// True when a cue may play: sounds are on and no meeting runs.
pub fn sound_allowed(sounds: bool, meeting_active: bool) -> bool {
    sounds && !meeting_active
}

/// What a transition asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Capture began: media, start cue.
    Started,
    /// Capture stopped and transcription follows: a tap leaves media.
    Stopped,
    /// The session ended well or was cancelled: media back, stop cue.
    Ended,
    /// The session failed: media back, error cue.
    Failed,
    /// A tap was dropped: media back, no cue.
    Tapped,
}

/// The effect of a state change, if any. `Idle` after a failure or a
/// cancellation is the second report of one exit and carries nothing.
pub fn effect_of(change: &StateChange) -> Option<Effect> {
    match (change.state, change.previous) {
        (State::Recording, State::Idle) => Some(Effect::Started),
        (State::Transcribing | State::Inserting, State::Recording) => Some(Effect::Stopped),
        (State::Cancelled, _) if change.reason.as_deref() == Some(TAP) => Some(Effect::Tapped),
        (State::Cancelled, _) => Some(Effect::Ended),
        (State::Failed, _) => Some(Effect::Failed),
        (State::Idle, State::Cancelled | State::Failed | State::Idle) => None,
        (State::Idle, _) => Some(Effect::Ended),
        _ => None,
    }
}

impl Feedback {
    /// Cue files go under `cache_dir`; `mock_log` names the QA file that
    /// records cue names instead of playing them; `meeting` is the
    /// meeting service's side of a dictation.
    pub fn new(
        config: Arc<RwLock<Loaded>>,
        cache_dir: PathBuf,
        mock_log: Option<PathBuf>,
        meeting: DictationLink,
    ) -> Self {
        Self {
            config,
            player: Player::new(cache_dir, mock_log),
            media: Media::new(Box::new(media::Wpctl), Box::new(media::Mpris)),
            meeting,
        }
    }

    /// Whether a meeting's streams are recording.
    fn meeting_active(&self) -> bool {
        self.meeting.capturing()
    }

    /// The media action and whether sounds are on; a capturing meeting
    /// leaves media alone, since muting or ducking the output would reach
    /// its system track.
    fn settings(&self) -> (WhileDictating, bool) {
        let loaded = self.config.read().unwrap_or_else(|p| p.into_inner());
        let c = &loaded.config;
        let media = if self.meeting_active() {
            WhileDictating::Nothing
        } else {
            media::effective(c.audio.while_dictating, c.hotkeys.pause_media)
        };
        (media, c.hotkeys.sounds)
    }

    /// Applies a session transition.
    pub fn on_state(&self, change: &StateChange) {
        crate::meeting_overlap::on_state(&self.meeting, change);
        let Some(effect) = effect_of(change) else {
            return;
        };
        let (while_dictating, sounds) = self.settings();
        match effect {
            Effect::Started => {
                self.media.started(while_dictating);
                self.cue(sounds, Cue::Start);
            }
            Effect::Stopped => self.media.stopped(),
            Effect::Ended | Effect::Failed | Effect::Tapped => {
                self.media.ended();
                match effect {
                    Effect::Failed => self.cue(sounds, Cue::Error),
                    Effect::Ended => self.cue(sounds, Cue::Stop),
                    Effect::Started | Effect::Stopped | Effect::Tapped => {}
                }
            }
        }
    }

    fn cue(&self, sounds: bool, cue: Cue) {
        if !sound_allowed(sounds, self.meeting_active()) {
            return;
        }
        if let Err(e) = self.player.play(cue) {
            tracing::warn!(cue = cue.name(), error = %e, "feedback sound not played");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(state: State, previous: State) -> StateChange {
        StateChange {
            job_id: "job".into(),
            state,
            previous,
            reason: None,
            insertion: None,
            first_words: None,
            timings: None,
            mode: None,
            notice: None,
            policy_hash: None,
        }
    }

    #[test]
    fn transitions_map_to_one_effect_each() {
        assert_eq!(
            effect_of(&change(State::Recording, State::Idle)),
            Some(Effect::Started)
        );
        assert_eq!(
            effect_of(&change(State::Transcribing, State::Recording)),
            Some(Effect::Stopped)
        );
        assert_eq!(
            effect_of(&change(State::Inserting, State::Transcribing)),
            None
        );
        assert_eq!(
            effect_of(&change(State::Idle, State::Inserting)),
            Some(Effect::Ended)
        );
        assert_eq!(
            effect_of(&change(State::Cancelled, State::Recording)),
            Some(Effect::Ended)
        );
        assert_eq!(effect_of(&change(State::Idle, State::Cancelled)), None);
        let tap = StateChange {
            reason: Some(TAP.into()),
            ..change(State::Cancelled, State::Recording)
        };
        assert_eq!(
            effect_of(&tap),
            Some(Effect::Tapped),
            "a tap plays no stop cue"
        );
        assert_eq!(
            effect_of(&change(State::Failed, State::Transcribing)),
            Some(Effect::Failed)
        );
        assert_eq!(effect_of(&change(State::Idle, State::Failed)), None);
    }

    #[test]
    fn sounds_are_off_by_default_and_silent_in_meetings() {
        assert!(!sound_allowed(false, false));
        assert!(sound_allowed(true, false));
        assert!(!sound_allowed(true, true));
    }
}
