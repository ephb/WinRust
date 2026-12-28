//! When the background check may show its popup. It is a new process every hour, so what was shown is kept in a file.
use std::time::Duration;

/// "Not now" on a new version: asked again after this long.
pub const AGAIN: Duration = Duration::from_secs(24 * 3600);

/// `shown`: the version of the last popup somebody saw and how long ago. `again`: None = once per version is enough.
pub fn due(shown: Option<(&str, Duration)>, version: &str, again: Option<Duration>) -> bool {
    shown.is_none_or(|(v, age)| v.trim() != version || again.is_some_and(|a| age >= a))
}

/// What an `autoupdate ...` command still does in a build whose self-update is switched off.
#[derive(Debug, PartialEq, Eq)]
pub enum WhileOff<'a> {
    /// `watch`, as the hourly SYSTEM task of an older install runs it: that task is deleted, nothing else happens.
    Watch,
    /// `off`: the task goes and the choice is recorded.
    TurnOff,
    /// `restart all`: programs that still run an older copy of themselves are started anew. Nothing is downloaded.
    RestartAll,
    /// `restart <id>`: the same for one component.
    Restart(&'a str),
    /// Everything that would check for, download or install a release: answered with "updates are switched off".
    Refuse,
}

/// `rest` is what follows `autoupdate` on the command line.
pub fn while_off<'a>(rest: &[&'a str]) -> WhileOff<'a> {
    match rest {
        ["watch"] => WhileOff::Watch,
        ["off"] => WhileOff::TurnOff,
        ["restart", "all"] => WhileOff::RestartAll,
        ["restart", id] => WhileOff::Restart(id),
        _ => WhileOff::Refuse,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_updates_off_only_cleanup_and_restarts_get_through() {
        assert_eq!(while_off(&["watch"]), WhileOff::Watch, "the task of an older install takes itself away");
        assert_eq!(while_off(&["off"]), WhileOff::TurnOff);
        assert_eq!(while_off(&["restart", "all"]), WhileOff::RestartAll);
        assert_eq!(while_off(&["restart", "topbar"]), WhileOff::Restart("topbar"));
        for refused in [&[][..], &["on"], &["apply"], &["now"], &["approved", "v9.9.9"], &["notify", "on"], &["notify", "off"], &["watch", "x"], &["restart"], &["restart", "a", "b"], &["WATCH"]] {
            assert_eq!(while_off(refused), WhileOff::Refuse, "{refused:?}");
        }
    }

    #[test]
    fn a_popup_is_shown_once_per_version_and_repeated_only_when_asked() {
        let hour = Duration::from_secs(3600);
        assert!(due(None, "v1.0.0", None), "never shown, or a game was in front");
        assert!(!due(Some(("v1.0.0\n", hour)), "v1.0.0", Some(AGAIN)));
        assert!(due(Some(("v1.0.0", AGAIN)), "v1.0.0", Some(AGAIN)));
        assert!(!due(Some(("v1.0.0", AGAIN * 9)), "v1.0.0", None));
        assert!(due(Some(("v1.0.0", hour)), "v1.0.1", None));
    }
}
