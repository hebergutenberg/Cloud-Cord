//! What the notifications store raises besides text messages and calls (module 348639), and the nudges the overlay
//! asks for when it mounts (module 427830).
//!
//! - [`nudges`]: the list `OVERLAY_MOUNTED` carries, one second after the overlay mounts.
//! - [`welcome`]: which buttons and footer the welcome nudge gets from that list.
//! - [`activity_kind`], [`activity_key`] and [`matches_activity`]: the activity messages (Join, Ask to Join, Request
//!   to Stream) that raise an urgent, 30 second toast, one per activity, user, channel and application.
//! - [`now_playing`]: when a friend starting a game raises the Now Playing toast.
//!
//! Every rule takes plain values, so it is tested without the stores.

use serde_json::Value;

/// `MessageActivityTypes` (`xL`, module 652215) of the activity messages the store handles.
pub const JOIN: u64 = 1;
pub const JOIN_REQUEST: u64 = 5;
pub const STREAM_REQUEST: u64 = 6;

/// `ActivityFlags.JOIN` (`jUm`).
pub const FLAG_JOIN: u64 = 1 << 1;

/// `eg`: a friend's Now Playing toast is not raised again within 30 minutes.
pub const NOW_PLAYING_RESEND_MS: f64 = 30. * 60. * 1000.;
/// `eI`: only a game started in the last two minutes counts.
pub const NOW_PLAYING_RECENT_MS: f64 = 2. * 60. * 1000.;

/// `Jr` (module 672396).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nudge {
    Welcome,
    GoLiveVoice,
    GoLiveNonVoice,
    ContentInventory,
}

/// What module 427830 reads before it mounts the nudges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NudgeInputs {
    /// `WELCOME_GENERAL`, `GO_LIVE_NUDGE` and `GAME_ACTIVITY` turned off.
    pub welcome_off: bool,
    pub go_live_off: bool,
    pub activity_off: bool,
    /// Module 880144: the media engine supports video and desktop capture in the app.
    pub can_go_live: bool,
    /// `getCurrentUserActiveStream` (module 616356): this account is streaming.
    pub streaming: bool,
    /// `qv()` (module 243612): the overlay's game is known.
    pub game: bool,
    /// In a voice channel of a known server.
    pub in_guild_voice: bool,
    /// `supports(VIDEO)` (module 754712), checked again by the store.
    pub supports_video: bool,
}

/// The nudges `OVERLAY_MOUNTED` carries (module 427830), with module 348639's own removal of the Go Live ones when the
/// engine has no video. Nothing at all when the welcome nudge is off.
pub fn nudges(inputs: NudgeInputs) -> Vec<Nudge> {
    let mut out = Vec::new();
    if inputs.welcome_off {
        return out;
    }
    out.push(Nudge::Welcome);
    let go_live = inputs.can_go_live && !inputs.streaming && inputs.game;
    if !inputs.go_live_off && go_live {
        out.push(if inputs.in_guild_voice {
            Nudge::GoLiveVoice
        } else {
            Nudge::GoLiveNonVoice
        });
    }
    if !inputs.activity_off {
        out.push(Nudge::ContentInventory);
    }
    if !inputs.supports_video {
        out.retain(|nudge| !matches!(nudge, Nudge::GoLiveVoice | Nudge::GoLiveNonVoice));
    }
    out
}

/// The welcome nudge's parts (`OVERLAY_MOUNTED` of module 348639).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Welcome {
    /// Cancel "Invite" (`6F9ivu`): this account has a joinable activity to invite to.
    pub invite: bool,
    /// Confirm "Go Live" (`U76Ft2`).
    pub go_live: bool,
    /// The footer listing the friends playing the game (module 907357 `ru`).
    pub friends_footer: bool,
}

/// `WELCOME` gives the Invite button when `tg(altId ?? id)` finds a joinable activity; either Go Live nudge gives the
/// Go Live button; `CONTENT_INVENTORY` gives the footer.
pub fn welcome(nudges: &[Nudge], joinable_activity: bool) -> Welcome {
    let mut out = Welcome::default();
    for nudge in nudges {
        match nudge {
            Nudge::Welcome => out.invite = joinable_activity,
            Nudge::GoLiveVoice | Nudge::GoLiveNonVoice => out.go_live = true,
            Nudge::ContentInventory => out.friends_footer = true,
        }
    }
    out
}

/// `tg` (module 243612): of this account's activities, the one with the JOIN flag for `application`, else any with
/// the JOIN flag.
pub fn joinable_activity<'a>(
    activities: &'a [Value],
    application: Option<&str>,
) -> Option<&'a Value> {
    let joinable = |activity: &&Value| activity["flags"].as_u64().unwrap_or(0) & FLAG_JOIN != 0;
    application
        .and_then(|id| {
            activities
                .iter()
                .filter(joinable)
                .find(|activity| activity["application_id"].as_str() == Some(id))
        })
        .or_else(|| activities.iter().find(joinable))
}

/// The activity type of a message the store answers with an activity toast, if it is one.
pub fn activity_kind(message: &Value) -> Option<u64> {
    let kind = message["activity"]["type"].as_u64()?;
    [JOIN, JOIN_REQUEST, STREAM_REQUEST]
        .contains(&kind)
        .then_some(kind)
}

/// `eT`'s unique key: `activity-{type}-{userId}-{channelId}-{applicationId ?? "none"}`.
pub fn activity_key(kind: u64, user: u64, channel: u64, application: Option<&str>) -> String {
    format!(
        "activity-{kind}-{user}-{channel}-{}",
        application.unwrap_or("none")
    )
}

/// The game's application ids the store tries in turn: the game, its activity's application, then its linked games.
pub fn candidate_applications(game: &str, alt: Option<&str>, linked: &[String]) -> Vec<String> {
    let mut out = vec![game.to_owned()];
    out.extend(alt.map(str::to_owned));
    out.extend(linked.iter().cloned());
    out
}

/// Whether `activity` (the sender's for Join, this account's for Ask to Join and Request to Stream) answers the
/// message: the same party for the first two, the same application for the third.
pub fn matches_activity(
    kind: u64,
    party: Option<&str>,
    activity: &Value,
    application: &str,
) -> bool {
    match kind {
        JOIN | JOIN_REQUEST => {
            activity["party"]["id"].as_str().is_some() && activity["party"]["id"].as_str() == party
        }
        STREAM_REQUEST => activity["application_id"].as_str() == Some(application),
        _ => false,
    }
}

/// What module 348639 `ev` reads for one friend playing a game.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NowPlayingInputs<'a> {
    pub friend: bool,
    /// Their `PLAYING` activity's start (`timestamps.start`, else `created_at`), in ms.
    pub started: Option<f64>,
    /// They are in this account's voice channel.
    pub same_voice: bool,
    /// The overlay's game (`qv().id`) and theirs.
    pub current_game: Option<&'a str>,
    pub their_game: &'a str,
    /// `showNowPlayingForDifferentGames` of the `2025-11-overlay-chat` experiment.
    pub show_different: bool,
    /// `NOW_PLAYING_DIFFERENT_GAMES` turned off.
    pub different_off: bool,
    /// `hasApplicationStatistic` or `isGameSeen`: this account knows the game.
    pub known_game: bool,
    /// When their toast for this game was last sent (or held back).
    pub last_sent: Option<f64>,
    pub now: f64,
}

/// What `ev` does for one friend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NowPlaying {
    /// Nothing changes.
    Skip,
    /// Within 30 minutes of the last one: only the timestamp moves on.
    Hold,
    /// Raise the toast and note the time.
    Send,
}

pub fn now_playing(inputs: NowPlayingInputs<'_>) -> NowPlaying {
    if !inputs.friend {
        return NowPlaying::Skip;
    }
    let Some(started) = inputs.started else {
        return NowPlaying::Skip;
    };
    if inputs.now - started >= NOW_PLAYING_RECENT_MS || inputs.same_voice {
        return NowPlaying::Skip;
    }
    let Some(current) = inputs.current_game else {
        return NowPlaying::Skip;
    };
    let different = current != inputs.their_game;
    if different && !(inputs.show_different && !inputs.different_off) {
        return NowPlaying::Skip;
    }
    if different && !inputs.known_game {
        return NowPlaying::Skip;
    }
    match inputs.last_sent {
        Some(at) if inputs.now - at <= NOW_PLAYING_RESEND_MS => NowPlaying::Hold,
        _ => NowPlaying::Send,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inputs() -> NudgeInputs {
        NudgeInputs {
            can_go_live: true,
            game: true,
            supports_video: true,
            ..NudgeInputs::default()
        }
    }

    #[test]
    fn the_nudges_follow_the_settings_and_go_live_rules() {
        assert_eq!(
            nudges(inputs()),
            vec![
                Nudge::Welcome,
                Nudge::GoLiveNonVoice,
                Nudge::ContentInventory
            ]
        );
        let voice = NudgeInputs {
            in_guild_voice: true,
            ..inputs()
        };
        assert_eq!(nudges(voice)[1], Nudge::GoLiveVoice);
        // Streaming already, no game, or no capture: no Go Live.
        for off in [
            NudgeInputs {
                streaming: true,
                ..inputs()
            },
            NudgeInputs {
                game: false,
                ..inputs()
            },
            NudgeInputs {
                can_go_live: false,
                ..inputs()
            },
            NudgeInputs {
                supports_video: false,
                ..inputs()
            },
            NudgeInputs {
                go_live_off: true,
                ..inputs()
            },
        ] {
            assert_eq!(nudges(off), vec![Nudge::Welcome, Nudge::ContentInventory]);
        }
        let quiet = NudgeInputs {
            activity_off: true,
            ..inputs()
        };
        assert_eq!(nudges(quiet), vec![Nudge::Welcome, Nudge::GoLiveNonVoice]);
        // The welcome switch turns them all off.
        let none = NudgeInputs {
            welcome_off: true,
            ..inputs()
        };
        assert!(nudges(none).is_empty());
    }

    #[test]
    fn the_welcome_nudge_takes_its_buttons_from_the_nudges() {
        let all = [Nudge::Welcome, Nudge::GoLiveVoice, Nudge::ContentInventory];
        assert_eq!(
            welcome(&all, true),
            Welcome {
                invite: true,
                go_live: true,
                friends_footer: true
            }
        );
        assert_eq!(welcome(&[Nudge::Welcome], false), Welcome::default());
    }

    #[test]
    fn a_joinable_activity_of_the_game_comes_first() {
        let activities = vec![
            json!({"application_id": "1", "flags": 0}),
            json!({"application_id": "2", "flags": 2}),
            json!({"application_id": "3", "flags": 3}),
        ];
        assert_eq!(
            joinable_activity(&activities, Some("3")).unwrap()["application_id"],
            "3"
        );
        assert_eq!(
            joinable_activity(&activities, Some("1")).unwrap()["application_id"],
            "2"
        );
        assert!(joinable_activity(&activities[..1], None).is_none());
    }

    #[test]
    fn activity_messages_are_keyed_and_matched() {
        assert_eq!(activity_kind(&json!({"activity": {"type": 5}})), Some(5));
        assert_eq!(activity_kind(&json!({"activity": {"type": 3}})), None);
        assert_eq!(activity_kind(&json!({"content": "hi"})), None);
        assert_eq!(activity_key(1, 7, 9, Some("4")), "activity-1-7-9-4");
        assert_eq!(activity_key(6, 7, 9, None), "activity-6-7-9-none");
        assert_eq!(
            candidate_applications("1", Some("2"), &["3".into()]),
            vec!["1", "2", "3"]
        );
        let party = json!({"party": {"id": "p"}, "application_id": "1"});
        assert!(matches_activity(JOIN, Some("p"), &party, "1"));
        assert!(matches_activity(JOIN_REQUEST, Some("p"), &party, "9"));
        assert!(!matches_activity(JOIN, Some("q"), &party, "1"));
        assert!(!matches_activity(JOIN, None, &json!({}), "1"));
        assert!(matches_activity(STREAM_REQUEST, None, &party, "1"));
        assert!(!matches_activity(STREAM_REQUEST, None, &party, "2"));
    }

    #[test]
    fn now_playing_needs_a_friend_who_just_started_the_same_game() {
        let base = NowPlayingInputs {
            friend: true,
            started: Some(1_000_000.),
            same_voice: false,
            current_game: Some("g"),
            their_game: "g",
            show_different: false,
            different_off: false,
            known_game: false,
            last_sent: None,
            now: 1_060_000.,
        };
        assert_eq!(now_playing(base), NowPlaying::Send);
        let not_friend = NowPlayingInputs {
            friend: false,
            ..base
        };
        assert_eq!(now_playing(not_friend), NowPlaying::Skip);
        let old = NowPlayingInputs {
            now: 1_000_000. + NOW_PLAYING_RECENT_MS,
            ..base
        };
        assert_eq!(now_playing(old), NowPlaying::Skip);
        let voice = NowPlayingInputs {
            same_voice: true,
            ..base
        };
        assert_eq!(now_playing(voice), NowPlaying::Skip);
        let no_game = NowPlayingInputs {
            current_game: None,
            ..base
        };
        assert_eq!(now_playing(no_game), NowPlaying::Skip);
        // Another game needs the experiment, the setting and a game this account knows.
        let other = NowPlayingInputs {
            their_game: "h",
            ..base
        };
        assert_eq!(now_playing(other), NowPlaying::Skip);
        let shown = NowPlayingInputs {
            show_different: true,
            known_game: true,
            ..other
        };
        assert_eq!(now_playing(shown), NowPlaying::Send);
        let off = NowPlayingInputs {
            different_off: true,
            ..shown
        };
        assert_eq!(now_playing(off), NowPlaying::Skip);
        // Within 30 minutes of the last one it is held back.
        let recent = NowPlayingInputs {
            last_sent: Some(base.now - 60_000.),
            ..base
        };
        assert_eq!(now_playing(recent), NowPlaying::Hold);
        let later = NowPlayingInputs {
            last_sent: Some(base.now - NOW_PLAYING_RESEND_MS - 1.),
            ..base
        };
        assert_eq!(now_playing(later), NowPlaying::Send);
    }
}
