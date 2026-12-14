//! FollowVoiceUser (`src/equicordplugins/followVoiceUser/index.tsx`): tracks a followed friend's
//! voice channel movements and emits join/leave decisions.

use dc_state::Id;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub only_when_in_voice: bool,
    pub leave_when_user_leaves: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            only_when_in_voice: true,
            leave_when_user_leaves: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FollowedTarget {
    pub user_id: Id,
    pub last_channel_id: Option<Id>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    None,
    Join { guild: Id, channel: Id },
    Leave,
}

pub fn decide(
    followed: &mut Option<FollowedTarget>,
    config: Config,
    moved_user: Id,
    guild: Id,
    new_channel: Option<Id>,
    my_channel: Option<Id>,
    is_friend: bool,
) -> Decision {
    let Some(target) = followed.as_mut() else {
        return Decision::None;
    };
    if target.user_id != moved_user || !is_friend {
        return Decision::None;
    }
    if config.only_when_in_voice && my_channel.is_none() {
        return Decision::None;
    }
    match new_channel {
        Some(channel) if target.last_channel_id != Some(channel) => {
            target.last_channel_id = Some(channel);
            if my_channel == Some(channel) {
                Decision::None
            } else {
                Decision::Join { guild, channel }
            }
        }
        None if config.leave_when_user_leaves => {
            target.last_channel_id = None;
            Decision::Leave
        }
        _ => Decision::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_friend_moves_and_respects_flags() {
        let mut followed = Some(FollowedTarget {
            user_id: 42,
            last_channel_id: None,
        });
        let strict = Config {
            only_when_in_voice: true,
            leave_when_user_leaves: false,
        };
        assert_eq!(
            decide(&mut followed, strict, 42, 10, Some(100), None, true),
            Decision::None
        );
        assert_eq!(
            decide(&mut followed, strict, 42, 10, Some(100), Some(99), true),
            Decision::Join {
                guild: 10,
                channel: 100
            }
        );
        // Same channel update does not re-trigger.
        assert_eq!(
            decide(&mut followed, strict, 42, 10, Some(100), Some(100), true),
            Decision::None
        );
        // Non-friend is ignored even if selected earlier.
        assert_eq!(
            decide(&mut followed, strict, 42, 10, Some(101), Some(100), false),
            Decision::None
        );
        // Leaving only disconnects when `leave_when_user_leaves` is true.
        assert_eq!(
            decide(&mut followed, strict, 42, 10, None, Some(100), true),
            Decision::None
        );
        let leave_cfg = Config {
            only_when_in_voice: false,
            leave_when_user_leaves: true,
        };
        assert_eq!(
            decide(&mut followed, leave_cfg, 42, 10, None, Some(100), true),
            Decision::Leave
        );
    }
}
