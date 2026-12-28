//! Local Spotify control through `libspotifyctl.dll` (bundled in `third_party/libspotifyctl`): Windows SMTC for playback and Core Audio for Spotify's own volume.
//! No account, OAuth or Premium needed.
use deckcore::i18n::{tr, trf};

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;

use std::sync::Arc;

use deckcore::{NowPlaying, SpotifyCommand};
use libloading::Library;

const DLL: &str = "libspotifyctl.dll";
const VOLUME_STEP: f32 = 0.05;

/// Mirror of `spotifyctl_playback_state` (x64 layout, 96 bytes).
#[repr(C)]
struct RawState {
    status: i32,
    artist: *const c_char,
    title: *const c_char,
    album: *const c_char,
    position_ms: i64,
    duration_ms: i64,
    album_art: *const u8,
    album_art_len: usize,
    can_seek: i32,
    can_skip_next: i32,
    can_skip_prev: i32,
    is_ad: i32,
    audible: i32,
    app_muted: i32,
    app_volume: f32,
}


type Handle = *mut c_void;

struct Fns {
    free: unsafe extern "C" fn(Handle),
    start: unsafe extern "C" fn(Handle),
    stop: unsafe extern "C" fn(Handle),
    is_running: unsafe extern "C" fn(Handle) -> i32,
    play: unsafe extern "C" fn(Handle) -> i32,
    pause: unsafe extern "C" fn(Handle) -> i32,
    next: unsafe extern "C" fn(Handle) -> i32,
    previous: unsafe extern "C" fn(Handle) -> i32,
    get_app_volume: unsafe extern "C" fn(Handle) -> f32,
    set_app_volume: unsafe extern "C" fn(Handle, f32) -> i32,
    is_app_muted: unsafe extern "C" fn(Handle) -> i32,
    set_app_muted: unsafe extern "C" fn(Handle, i32) -> i32,
    open_uri: unsafe extern "C" fn(Handle, *const c_char) -> i32,
    latest_state: unsafe extern "C" fn(Handle, *mut RawState) -> i32,
}

pub struct Spotify {
    f: Fns,
    h: Handle,
    _lib: Library,
}

// The handle is only ever used behind a Mutex.
unsafe impl Send for Spotify {}

/// Loads the library on first use.
pub fn ensure_loaded(slot: &mut Option<Spotify>) -> Result<(), String> {
    if slot.is_none() {
        *slot = Some(Spotify::load()?);
    }
    Ok(())
}

fn find_dll() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let beside = dir.join(DLL);
    if beside.exists() {
        return Some(beside);
    }
    // Development builds: walk up to the repository's third_party/ folder.
    dir.ancestors()
        .map(|a| a.join("third_party").join("libspotifyctl").join(DLL))
        .find(|p| p.exists())
}

impl Spotify {
    pub fn load() -> Result<Self, String> {
        let path = find_dll().ok_or_else(|| format!("{DLL} não encontrada ao lado do app"))?;
        unsafe {
            let lib = Library::new(&path).map_err(|e| trf("Falha ao carregar {}: {}", &[&DLL, &e]))?;
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get($name).map_err(|e| format!("{DLL} sem a função esperada: {e}"))?
                };
            }
            let new: unsafe extern "C" fn() -> Handle = sym!(b"spotifyctl_new\0");
            let f = Fns {
                free: sym!(b"spotifyctl_free\0"),
                start: sym!(b"spotifyctl_start\0"),
                stop: sym!(b"spotifyctl_stop\0"),
                is_running: sym!(b"spotifyctl_is_running\0"),
                play: sym!(b"spotifyctl_play\0"),
                pause: sym!(b"spotifyctl_pause\0"),
                next: sym!(b"spotifyctl_next\0"),
                previous: sym!(b"spotifyctl_previous\0"),
                get_app_volume: sym!(b"spotifyctl_get_app_volume\0"),
                set_app_volume: sym!(b"spotifyctl_set_app_volume\0"),
                is_app_muted: sym!(b"spotifyctl_is_app_muted\0"),
                set_app_muted: sym!(b"spotifyctl_set_app_muted\0"),
                open_uri: sym!(b"spotifyctl_open_uri\0"),
                latest_state: sym!(b"spotifyctl_latest_state\0"),
            };
            let h = new();
            if h.is_null() {
                return Err(tr("spotifyctl_new() falhou").into());
            }
            (f.start)(h);
            Ok(Self { f, h, _lib: lib })
        }
    }

    /// Spotify may have been opened after us; restarting the monitor picks it up.
    fn ensure_running(&self) -> Result<(), String> {
        unsafe {
            if (self.f.is_running)(self.h) != 0 {
                return Ok(());
            }
            (self.f.stop)(self.h);
            (self.f.start)(self.h);
            if (self.f.is_running)(self.h) != 0 {
                Ok(())
            } else {
                Err(tr("O Spotify não está aberto").into())
            }
        }
    }

    pub fn now_playing(&self) -> Option<NowPlaying> {
        unsafe {
            if (self.f.is_running)(self.h) == 0 {
                // Spotify may have started after Portfifine: restart the monitor once to attach.
                (self.f.stop)(self.h);
                (self.f.start)(self.h);
                if (self.f.is_running)(self.h) == 0 {
                    return None;
                }
            }
            let mut raw: RawState = std::mem::zeroed();
            if (self.f.latest_state)(self.h, &mut raw) == 0 {
                return None;
            }
            let text = |p: *const c_char| {
                if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
            };
            let art: Arc<[u8]> = if raw.album_art.is_null() || raw.album_art_len == 0 {
                Arc::from(Vec::new())
            } else {
                Arc::from(std::slice::from_raw_parts(raw.album_art, raw.album_art_len))
            };
            Some(NowPlaying {
                title: text(raw.title),
                artist: text(raw.artist),
                playing: raw.status == 3 || raw.status == 4,
                art,
            })
        }
    }

    pub fn run(&self, cmd: SpotifyCommand) -> Result<(), String> {
        unsafe {
            if cmd == SpotifyCommand::Open {
                let uri = CString::new("spotify:").unwrap();
                (self.f.open_uri)(self.h, uri.as_ptr());
                return Ok(());
            }
            self.ensure_running()?;
            let ok = match cmd {
                SpotifyCommand::Open => unreachable!(),
                SpotifyCommand::PlayPause | SpotifyCommand::NowPlaying => {
                    if self.now_playing().is_some_and(|s| s.playing) {
                        (self.f.pause)(self.h)
                    } else {
                        (self.f.play)(self.h)
                    }
                }
                SpotifyCommand::Next => (self.f.next)(self.h),
                SpotifyCommand::Previous => (self.f.previous)(self.h),
                SpotifyCommand::VolumeUp | SpotifyCommand::VolumeDown => {
                    let v = (self.f.get_app_volume)(self.h);
                    if v < 0.0 {
                        return Err(tr("Comece a tocar algo no Spotify para ajustar o volume").into());
                    }
                    let step = if cmd == SpotifyCommand::VolumeUp { VOLUME_STEP } else { -VOLUME_STEP };
                    (self.f.set_app_volume)(self.h, (v + step).clamp(0.0, 1.0))
                }
                SpotifyCommand::Mute => {
                    let muted = (self.f.is_app_muted)(self.h) != 0;
                    (self.f.set_app_muted)(self.h, (!muted) as i32)
                }
            };
            if ok != 0 {
                Ok(())
            } else {
                Err(trf("O Spotify não respondeu ao comando \"{}\"", &[&(cmd.label())]))
            }
        }
    }
}

impl Drop for Spotify {
    fn drop(&mut self) {
        unsafe {
            (self.f.stop)(self.h);
            (self.f.free)(self.h);
        }
    }
}

/// Icons from the bundled Fifine plugin, reused as key images.
pub fn icon(cmd: SpotifyCommand) -> &'static [u8] {
    macro_rules! png {
        ($f:literal) => {
            include_bytes!(concat!("../../../assets/spotify/", $f))
        };
    }
    match cmd {
        SpotifyCommand::Open => png!("spotify.png"),
        SpotifyCommand::PlayPause => png!("playpause.png"),
        SpotifyCommand::Previous => png!("previous.png"),
        SpotifyCommand::Next => png!("next.png"),
        SpotifyCommand::VolumeDown => png!("voldown.png"),
        SpotifyCommand::VolumeUp => png!("volup.png"),
        SpotifyCommand::Mute => png!("voldown.png"),
        SpotifyCommand::NowPlaying => png!("nowplaying.png"),
    }
}
