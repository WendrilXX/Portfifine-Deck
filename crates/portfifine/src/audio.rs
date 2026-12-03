//! Windows speaker volume / mute and microphone mute through Core Audio
//! (`IAudioEndpointVolume` on the default output and input devices).

use deckcore::{AudioCommand, AudioState};
use windows::core::Result;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eConsole, eRender, EDataFlow, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};


/// Must be called once on every thread that uses this module.
pub fn init_thread() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn endpoint(flow: EDataFlow) -> Result<IAudioEndpointVolume> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(flow, eConsole)?;
        device.Activate(CLSCTX_ALL, None)
    }
}

/// Current speaker volume/mute and microphone mute (`None` if there is no microphone).
pub fn state() -> Option<AudioState> {
    unsafe {
        let speaker = endpoint(eRender).ok()?;
        let volume = (speaker.GetMasterVolumeLevelScalar().ok()? * 100.0).round() as u8;
        let muted = speaker.GetMute().ok()?.as_bool();
        let mic_muted = endpoint(eCapture).ok().and_then(|m| m.GetMute().ok()).map(|b| b.as_bool());
        Some(AudioState { volume, muted, mic_muted })
    }
}

/// `amount`: step of Volume +/− or level of SetVolume, in percent (defaults when `None`).
pub fn run(command: AudioCommand, amount: Option<u8>) -> std::result::Result<(), String> {
    let result = unsafe {
        match command {
            AudioCommand::SetVolume => endpoint(eRender).and_then(|s| {
                let level = amount.unwrap_or(deckcore::action::VOLUME_LEVEL).min(100) as f32 / 100.0;
                s.SetMute(false, std::ptr::null())?;
                s.SetMasterVolumeLevelScalar(level, std::ptr::null())
            }),
            AudioCommand::VolumeUp | AudioCommand::VolumeDown => endpoint(eRender).and_then(|s| {
                let v = s.GetMasterVolumeLevelScalar()?;
                let size = amount.unwrap_or(deckcore::action::VOLUME_STEP).clamp(1, 100) as f32 / 100.0;
                let step = if command == AudioCommand::VolumeUp { size } else { -size };
                // Raising the volume also unmutes, like the keyboard volume keys.
                if command == AudioCommand::VolumeUp {
                    s.SetMute(false, std::ptr::null())?;
                }
                s.SetMasterVolumeLevelScalar((v + step).clamp(0.0, 1.0), std::ptr::null())
            }),
            AudioCommand::ToggleMute => endpoint(eRender).and_then(|s| {
                let muted = s.GetMute()?.as_bool();
                s.SetMute(!muted, std::ptr::null())
            }),
            AudioCommand::ToggleMic => endpoint(eCapture).and_then(|m| {
                let muted = m.GetMute()?.as_bool();
                m.SetMute(!muted, std::ptr::null())
            }),
        }
    };
    result.map_err(|e| match command {
        AudioCommand::ToggleMic => deckcore::i18n::trf("Nenhum microfone padrão encontrado ({})", &[&e]),
        _ => deckcore::i18n::trf("Não foi possível controlar o som do Windows ({})", &[&e]),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_real_audio_state_when_a_device_exists() {
        super::init_thread();
        if let Some(state) = super::state() {
            assert!(state.volume <= 100);
            eprintln!("audio now: {state:?}");
        }
    }
}
