//! Soundboard: plays audio files without blocking anything else. The output device is opened
//! on first use, so idle Portfifine keeps no audio stream open.
use deckcore::i18n::trf;

use std::fs::File;
use std::sync::mpsc::{self, Sender};
use std::thread;

use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player};

enum Command {
    Play { path: String, volume: u8, report: Box<dyn Fn(String) + Send> },
    StopAll,
}

#[derive(Clone)]
pub struct Soundboard {
    tx: Sender<Command>,
}

impl Soundboard {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel::<Command>();
        thread::Builder::new()
            .name("sound".into())
            .spawn(move || {
                let mut sink: Option<MixerDeviceSink> = None;
                let mut playing: Vec<Player> = Vec::new();
                for cmd in rx {
                    playing.retain(|p| !p.empty());
                    match cmd {
                        Command::StopAll => {
                            for p in playing.drain(..) {
                                p.stop();
                            }
                        }
                        Command::Play { path, volume, report } => {
                            if sink.is_none() {
                                match DeviceSinkBuilder::open_default_sink() {
                                    Ok(mut s) => {
                                        s.log_on_drop(false);
                                        sink = Some(s);
                                    }
                                    Err(e) => {
                                        report(trf("Sem saída de áudio: {}", &[&e]));
                                        continue;
                                    }
                                }
                            }
                            let decoded = File::open(&path)
                                .map_err(|e| trf("Não foi possível abrir \"{}\": {}", &[&path, &e]))
                                .and_then(|f| Decoder::try_from(f).map_err(|e| trf("Formato não suportado em \"{}\": {}", &[&path, &e])));
                            match decoded {
                                Ok(source) => {
                                    let player = Player::connect_new(sink.as_ref().unwrap().mixer());
                                    player.set_volume(volume.min(100) as f32 / 100.0);
                                    player.append(source);
                                    playing.push(player);
                                }
                                Err(e) => report(e),
                            }
                        }
                    }
                }
            })
            .expect("spawning sound thread");
        Self { tx }
    }

    pub fn play(&self, path: &str, volume: u8, report: impl Fn(String) + Send + 'static) {
        let _ = self.tx.send(Command::Play { path: path.to_string(), volume, report: Box::new(report) });
    }

    pub fn stop_all(&self) {
        let _ = self.tx.send(Command::StopAll);
    }
}
