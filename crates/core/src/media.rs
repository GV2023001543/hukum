//! What Windows says is playing, the same as in its volume panel. Browsers
//! and players tell Windows, so this does not depend on how a page looks.
//! The titles stay in memory and are never logged.

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playing {
    pub title: String,
    /// False: it is paused or stopped.
    pub now: bool,
}

/// Everything that plays or waits. Empty if Windows does not say.
pub fn list() -> Vec<Playing> {
    let read = |session: Session| -> windows::core::Result<Playing> {
        Ok(Playing {
            now: session.GetPlaybackInfo()?.PlaybackStatus()? == Playback::Playing,
            title: session
                .TryGetMediaPropertiesAsync()?
                .join()?
                .Title()?
                .to_string_lossy(),
        })
    };
    let all = || -> windows::core::Result<Vec<Playing>> {
        let sessions = Manager::RequestAsync()?.join()?.GetSessions()?;
        Ok(sessions.into_iter().filter_map(|s| read(s).ok()).collect())
    };
    all().unwrap_or_default()
}

/// Only letters and digits. Pages add invisible marks to their titles.
fn letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Does the video in the window with this title play? `None`: Windows does
/// not know it.
pub fn state_of(window_title: &str, list: &[Playing]) -> Option<bool> {
    let shown = letters(window_title);
    let mut mine = list
        .iter()
        .filter(|p| {
            let title = letters(&p.title);
            !title.is_empty() && shown.contains(&title)
        })
        .peekable();
    mine.peek()?;
    Some(mine.any(|p| p.now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_matched_by_its_title() {
        let list = [
            Playing {
                title: "Tholu Bommalata @tfc".into(),
                now: true,
            },
            Playing {
                title: "Other song".into(),
                now: false,
            },
        ];
        let window = "(2) Tholu Bommalata \u{202a}@tfc\u{202c} - YouTube - Google Chrome";
        assert_eq!(state_of(window, &list), Some(true));
        assert_eq!(state_of("Other song - YouTube", &list), Some(false));
        assert_eq!(state_of("News", &list), None);
        assert_eq!(state_of("News", &[]), None);
    }
}
