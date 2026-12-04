//! Play/pause, next, previous and stop through Windows' media sessions (the controls in the
//! volume flyout). They reach the player directly (Spotify, a browser tab, a video app…), so they
//! work whatever window is in front. A simulated media key goes to the focused window first, and
//! games that read the keyboard themselves never pass it on.

use deckcore::MediaKey;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Sessions;

/// Sends `key` to the player Windows considers current. `Ok(false)`: no player has a media
/// session, the player does not offer that control, or it refused; the caller then falls back to
/// the media key (browsers, for one, still handle the key themselves).
/// The thread must have COM initialised (`audio::init_thread`).
pub fn control(key: MediaKey) -> windows::core::Result<bool> {
    let sessions = Sessions::RequestAsync()?.join()?;
    let Ok(session) = sessions.GetCurrentSession() else { return Ok(false) };
    // Windows answers "done" to a skip even when the player has no next/previous (a single
    // video in a browser tab): ask only for what the player says it offers.
    let controls = session.GetPlaybackInfo()?.Controls()?;
    let offered = match key {
        MediaKey::PlayPause => controls.IsPlayPauseToggleEnabled()? || controls.IsPlayEnabled()? || controls.IsPauseEnabled()?,
        MediaKey::Next => controls.IsNextEnabled()?,
        MediaKey::Previous => controls.IsPreviousEnabled()?,
        MediaKey::Stop => controls.IsStopEnabled()?,
        MediaKey::VolumeUp | MediaKey::VolumeDown | MediaKey::Mute => false,
    };
    if !offered {
        return Ok(false);
    }
    let request = match key {
        MediaKey::PlayPause => session.TryTogglePlayPauseAsync()?,
        MediaKey::Next => session.TrySkipNextAsync()?,
        MediaKey::Previous => session.TrySkipPreviousAsync()?,
        MediaKey::Stop => session.TryStopAsync()?,
        MediaKey::VolumeUp | MediaKey::VolumeDown | MediaKey::Mute => return Ok(false),
    };
    request.join()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read-only: the title Windows shows for the current player.
    #[test]
    #[ignore]
    fn media_title() {
        crate::audio::init_thread();
        let sessions = Sessions::RequestAsync().unwrap().join().unwrap();
        if let Ok(s) = sessions.GetCurrentSession() {
            let p = s.TryGetMediaPropertiesAsync().unwrap().join().unwrap();
            println!("title: {}", p.Title().unwrap());
        }
    }

    /// Read-only: lists the media session Windows would control (plays nothing).
    /// `cargo test -p portfifine media_sessions -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn media_sessions_are_reachable() {
        crate::audio::init_thread();
        let sessions = Sessions::RequestAsync().unwrap().join().unwrap();
        match sessions.GetCurrentSession() {
            Ok(s) => println!("current session: {}", s.SourceAppUserModelId().unwrap()),
            Err(_) => println!("no media session right now"),
        }
        let all = sessions.GetSessions().unwrap();
        println!("sessions: {}", all.Size().unwrap());
        for i in 0..all.Size().unwrap() {
            let s = all.GetAt(i).unwrap();
            let info = s.GetPlaybackInfo().unwrap();
            let c = info.Controls().unwrap();
            println!(
                "  {} | status {:?} | play {} pause {} toggle {} next {} prev {} stop {}",
                s.SourceAppUserModelId().unwrap(),
                info.PlaybackStatus().unwrap(),
                c.IsPlayEnabled().unwrap(),
                c.IsPauseEnabled().unwrap(),
                c.IsPlayPauseToggleEnabled().unwrap(),
                c.IsNextEnabled().unwrap(),
                c.IsPreviousEnabled().unwrap(),
                c.IsStopEnabled().unwrap()
            );
        }
    }
}
