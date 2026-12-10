//! Native Windows WASAPI audio playback engine powered by `rodio` + `symphonia`.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rodio::{Decoder, OutputStream, Sink, Source};

use crate::domain::clamp_volume;
use crate::error::AppError;

/// Commands sent from the UI to the background `rodio` audio thread.
#[derive(Debug)]
pub enum AudioCmd {
    LoadAndPlay { path: PathBuf, duration_secs: u64 },
    TogglePause,
    Seek(Duration),
    SetVolume(f32),
    Shutdown,
}

/// Events emitted by the audio worker back to the UI.
#[derive(Debug, Clone)]
pub enum AudioEvent {
    StateChanged {
        is_playing: bool,
        position_secs: u64,
        duration_secs: u64,
    },
    TrackEnded,
    Error(String),
}

/// Verifies that `path` can be decoded by `rodio`/`symphonia` and returns its
/// `(channels, sample_rate)` without playing audio — used by `--live-audio-check`.
pub fn verify_audio_decodable(path: &Path) -> Result<(u16, u32), AppError> {
    let file = File::open(path)
        .map_err(|e| AppError::io(format!("opening '{}'", path.display()), e))?;
    let mut decoder = Decoder::new(BufReader::new(file))
        .map_err(|e| AppError::Audio(format!("decoding '{}': {e}", path.display())))?;
    let channels = decoder.channels();
    let sample_rate = decoder.sample_rate();
    // Pull at least one decoded PCM sample to confirm real audio data decodes.
    if decoder.next().is_none() {
        return Err(AppError::Audio("decoded stream produced 0 samples".into()));
    }
    Ok((channels, sample_rate))
}

/// Handle controlling the dedicated background `rodio` WASAPI thread.
pub struct AudioHandle {
    cmd_tx: Sender<AudioCmd>,
    event_rx: std::sync::Mutex<Receiver<AudioEvent>>,
    worker: Option<JoinHandle<()>>,
}

impl AudioHandle {
    /// Spawns the background audio worker thread.
    pub fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<AudioCmd>();
        let (event_tx, event_rx) = mpsc::channel::<AudioEvent>();

        let worker = thread::Builder::new()
            .name("spotify-lite-audio".into())
            .spawn(move || run_audio_worker(cmd_rx, event_tx))
            .ok();

        Self {
            cmd_tx,
            event_rx: std::sync::Mutex::new(event_rx),
            worker,
        }
    }

    /// Sends a command to the audio worker.
    pub fn send(&self, cmd: AudioCmd) {
        let _ = self.cmd_tx.send(cmd);
    }

    /// Drains all pending [`AudioEvent`]s without blocking.
    pub fn drain_events(&self) -> Vec<AudioEvent> {
        let mut out = Vec::new();
        if let Ok(rx) = self.event_rx.lock() {
            while let Ok(ev) = rx.try_recv() {
                out.push(ev);
            }
        }
        out
    }

    /// Shuts down the worker thread and releases the WASAPI audio device cleanly.
    pub fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(AudioCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AudioHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_audio_worker(cmd_rx: Receiver<AudioCmd>, event_tx: Sender<AudioEvent>) {
    let (_stream, stream_handle) = match OutputStream::try_default() {
        Ok(pair) => pair,
        Err(err) => {
            let _ = event_tx.send(AudioEvent::Error(format!(
                "Không mở được thiết bị loa Windows: {err}"
            )));
            for cmd in cmd_rx {
                if matches!(cmd, AudioCmd::Shutdown) {
                    break;
                }
            }
            return;
        }
    };

    let mut sink: Option<Sink> = None;
    let mut volume: f32 = 0.8;
    let mut track_duration_secs: u64 = 0;
    let mut active_track = false;
    let mut last_tick = Instant::now();

    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(120)) {
            Ok(AudioCmd::LoadAndPlay {
                path,
                duration_secs,
            }) => {
                if let Some(old) = sink.take() {
                    old.stop();
                }
                match load_into_sink(&stream_handle, &path, volume) {
                    Ok((new_sink, detected_secs)) => {
                        track_duration_secs = if duration_secs > 0 {
                            duration_secs
                        } else {
                            detected_secs
                        };
                        active_track = true;
                        sink = Some(new_sink);
                        let _ = event_tx.send(AudioEvent::StateChanged {
                            is_playing: true,
                            position_secs: 0,
                            duration_secs: track_duration_secs,
                        });
                    }
                    Err(err) => {
                        active_track = false;
                        let _ = event_tx.send(AudioEvent::Error(err.to_string()));
                    }
                }
            }
            Ok(AudioCmd::TogglePause) => {
                if let Some(s) = &sink {
                    if s.is_paused() {
                        s.play();
                    } else {
                        s.pause();
                    }
                    let _ = event_tx.send(AudioEvent::StateChanged {
                        is_playing: !s.is_paused(),
                        position_secs: s.get_pos().as_secs(),
                        duration_secs: track_duration_secs,
                    });
                }
            }
            Ok(AudioCmd::Seek(target)) => {
                if let Some(s) = &sink {
                    let clamped = if track_duration_secs > 0 {
                        target.min(Duration::from_secs(track_duration_secs))
                    } else {
                        target
                    };
                    if let Err(err) = s.try_seek(clamped) {
                        let _ = event_tx.send(AudioEvent::Error(format!(
                            "Không tua được bài này: {err:?}"
                        )));
                    } else {
                        let _ = event_tx.send(AudioEvent::StateChanged {
                            is_playing: !s.is_paused(),
                            position_secs: clamped.as_secs(),
                            duration_secs: track_duration_secs,
                        });
                    }
                }
            }
            Ok(AudioCmd::SetVolume(v)) => {
                volume = clamp_volume(v);
                if let Some(s) = &sink {
                    s.set_volume(volume);
                }
            }
            Ok(AudioCmd::Shutdown) => {
                if let Some(old) = sink.take() {
                    old.stop();
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(old) = sink.take() {
                    old.stop();
                }
                break;
            }
        }

        if active_track && last_tick.elapsed() >= Duration::from_millis(350) {
            last_tick = Instant::now();
            if let Some(s) = &sink {
                if s.empty() {
                    active_track = false;
                    let _ = event_tx.send(AudioEvent::TrackEnded);
                } else {
                    let _ = event_tx.send(AudioEvent::StateChanged {
                        is_playing: !s.is_paused(),
                        position_secs: s.get_pos().as_secs(),
                        duration_secs: track_duration_secs,
                    });
                }
            }
        }
    }
}

fn load_into_sink(
    stream_handle: &rodio::OutputStreamHandle,
    path: &Path,
    volume: f32,
) -> Result<(Sink, u64), AppError> {
    let file = File::open(path)
        .map_err(|e| AppError::io(format!("mở file '{}'", path.display()), e))?;
    let source = Decoder::new(BufReader::new(file))
        .map_err(|e| AppError::Audio(format!("giải mã '{}': {e}", path.display())))?;
    let detected = source.total_duration().map(|d| d.as_secs()).unwrap_or(0);
    let sink = Sink::try_new(stream_handle)
        .map_err(|e| AppError::Audio(format!("tạo audio sink: {e}")))?;
    sink.set_volume(volume);
    sink.append(source);
    sink.play();
    Ok((sink, detected))
}
