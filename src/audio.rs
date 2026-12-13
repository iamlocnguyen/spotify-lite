//! Native Windows WASAPI audio playback engine powered by `rodio` + `symphonia`.

use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rodio::{Decoder, OutputStream, Sink, Source};
use tokio::sync::mpsc as async_mpsc;

use crate::domain::clamp_volume;
use crate::error::AppError;

/// Commands sent from the UI to the background `rodio` audio thread.
#[derive(Debug)]
pub enum AudioCmd {
    LoadAndPlay {
        gen_id: u64,
        path: PathBuf,
        duration_secs: u64,
    },
    /// Stops current playback and releases WASAPI for any generation `<= gen_id`.
    Stop { gen_id: u64 },
    TogglePause,
    Seek(Duration),
    SetVolume(f32),
    Shutdown,
}

/// Events emitted by the audio worker back to the UI, tagged with the track's
/// generation ID so stale events from previous tracks can never overwrite UI state.
#[derive(Debug, Clone)]
pub enum AudioEvent {
    StateChanged {
        gen_id: u64,
        is_playing: bool,
        position_secs: u64,
        duration_secs: u64,
    },
    TrackEnded {
        gen_id: u64,
    },
    Error {
        gen_id: u64,
        message: String,
    },
}

impl AudioEvent {
    /// Returns the playback generation ID associated with this audio event.
    pub fn gen_id(&self) -> u64 {
        match self {
            Self::StateChanged { gen_id, .. }
            | Self::TrackEnded { gen_id }
            | Self::Error { gen_id, .. } => *gen_id,
        }
    }
}

/// Returns `true` if `candidate` is newer than or equal to `current` under
/// `u64::wrapping_add` semantics.
pub fn is_newer_or_equal_gen(candidate: u64, current: u64) -> bool {
    candidate.wrapping_sub(current) < (1_u64 << 63)
}

/// Inspects an audio file using `rodio`/`symphonia` without playing audio,
/// returning `(channels, sample_rate, detected_duration_secs)`.
///
/// # Errors
/// Returns [`AppError::Io`] if the file cannot be opened, or [`AppError::Audio`]
/// if the stream cannot be decoded or produces zero PCM samples.
pub fn inspect_audio_file(path: &Path) -> Result<(u16, u32, u64), AppError> {
    let file = File::open(path)
        .map_err(|e| AppError::io(format!("opening '{}'", path.display()), e))?;
    let mut decoder = Decoder::new(BufReader::new(file))
        .map_err(|e| AppError::Audio(format!("decoding '{}': {e}", path.display())))?;
    let channels = decoder.channels();
    let sample_rate = decoder.sample_rate();
    let duration_secs = decoder.total_duration().map(|d| d.as_secs()).unwrap_or(0);
    // Pull at least one decoded PCM sample to confirm real audio data decodes.
    if decoder.next().is_none() {
        return Err(AppError::Audio("decoded stream produced 0 samples".into()));
    }
    Ok((channels, sample_rate, duration_secs))
}

/// Verifies that `path` can be decoded by `rodio`/`symphonia` and returns its
/// `(channels, sample_rate)` without playing audio — used by `--live-audio-check`.
pub fn verify_audio_decodable(path: &Path) -> Result<(u16, u32), AppError> {
    let (channels, sample_rate, _) = inspect_audio_file(path)?;
    Ok((channels, sample_rate))
}

/// Verifies that `path` supports seeking to `target` and still yields PCM samples
/// afterward (`try_seek` check for native `.m4a` and `.mp3` files).
pub fn verify_audio_seekable(path: &Path, target: Duration) -> Result<(), AppError> {
    let file = File::open(path)
        .map_err(|e| AppError::io(format!("opening '{}'", path.display()), e))?;
    let mut decoder = Decoder::new(BufReader::new(file))
        .map_err(|e| AppError::Audio(format!("decoding '{}': {e}", path.display())))?;
    decoder
        .try_seek(target)
        .map_err(|e| AppError::Audio(format!("seeking '{}' to {:?}: {e:?}", path.display(), target)))?;
    if decoder.next().is_none() {
        return Err(AppError::Audio(format!(
            "seeked stream '{}' produced 0 samples",
            path.display()
        )));
    }
    Ok(())
}

/// Cloneable subscription handle passed into `iced::Subscription::run_with` to
/// wake the UI immediately on every [`AudioEvent`].
#[derive(Clone)]
pub struct AudioEventSource {
    id: u64,
    pub rx: Arc<Mutex<Option<async_mpsc::UnboundedReceiver<AudioEvent>>>>,
}

impl Hash for AudioEventSource {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

/// Handle controlling the dedicated background `rodio` WASAPI thread.
pub struct AudioHandle {
    cmd_tx: Sender<AudioCmd>,
    event_source: AudioEventSource,
    worker: Option<JoinHandle<()>>,
}

impl AudioHandle {
    /// Spawns the background audio worker thread.
    pub fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<AudioCmd>();
        let (event_tx, event_rx) = async_mpsc::unbounded_channel::<AudioEvent>();

        let worker = thread::Builder::new()
            .name("spotify-lite-audio".into())
            .spawn(move || run_audio_worker(cmd_rx, event_tx))
            .ok();

        Self {
            cmd_tx,
            event_source: AudioEventSource {
                id: 1,
                rx: Arc::new(Mutex::new(Some(event_rx))),
            },
            worker,
        }
    }

    /// Returns a cloneable [`AudioEventSource`] for `iced::Subscription::run_with`.
    pub fn event_source(&self) -> AudioEventSource {
        self.event_source.clone()
    }

    /// Sends a command to the audio worker.
    pub fn send(&self, cmd: AudioCmd) {
        let _ = self.cmd_tx.send(cmd);
    }

    /// Drains all pending [`AudioEvent`]s without blocking (used by `--self-check`).
    pub fn drain_events(&self) -> Vec<AudioEvent> {
        let mut out = Vec::new();
        if let Ok(mut guard) = self.event_source.rx.lock()
            && let Some(rx) = guard.as_mut()
        {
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

/// Runs the dedicated background audio loop.
///
/// Opens a fresh `OutputStream::try_default()` on every `LoadAndPlay` and drops
/// it when idle or on error so Windows default audio device switches (headphones,
/// Bluetooth, sleep/wake) never leave the player stuck on a dead WASAPI stream.
fn run_audio_worker(
    cmd_rx: Receiver<AudioCmd>,
    event_tx: async_mpsc::UnboundedSender<AudioEvent>,
) {
    let mut output_stream: Option<(OutputStream, rodio::OutputStreamHandle)> = None;
    let mut sink: Option<Sink> = None;
    let mut volume: f32 = 0.8;
    let mut track_duration_secs: u64 = 0;
    let mut active_track = false;
    let mut active_gen: u64 = 0;
    let mut last_tick = Instant::now();
    let mut last_sent_pos: Option<u64> = None;

    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(120)) {
            Ok(AudioCmd::Stop { gen_id }) => {
                if !is_newer_or_equal_gen(gen_id, active_gen) {
                    continue;
                }
                active_gen = gen_id;
                active_track = false;
                last_sent_pos = None;
                if let Some(old) = sink.take() {
                    old.stop();
                }
                // Drop OutputStream immediately so the old track stops and WASAPI is released.
                output_stream = None;
            }
            Ok(AudioCmd::LoadAndPlay {
                gen_id,
                path,
                duration_secs,
            }) => {
                if !is_newer_or_equal_gen(gen_id, active_gen) {
                    continue;
                }
                active_gen = gen_id;
                // Stop sink before dropping OutputStream so WASAPI releases cleanly.
                if let Some(old) = sink.take() {
                    old.stop();
                }
                output_stream = None;

                match open_and_play_track(&path, volume) {
                    Ok((stream, handle, new_sink, detected_secs)) => {
                        track_duration_secs = if duration_secs > 0 {
                            duration_secs
                        } else {
                            detected_secs
                        };
                        active_track = true;
                        last_sent_pos = Some(0);
                        last_tick = Instant::now();
                        output_stream = Some((stream, handle));
                        sink = Some(new_sink);
                        let _ = event_tx.send(AudioEvent::StateChanged {
                            gen_id: active_gen,
                            is_playing: true,
                            position_secs: 0,
                            duration_secs: track_duration_secs,
                        });
                    }
                    Err(err) => {
                        active_track = false;
                        last_sent_pos = None;
                        let _ = event_tx.send(AudioEvent::Error {
                            gen_id: active_gen,
                            message: err.to_string(),
                        });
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
                    let pos = s.get_pos().as_secs();
                    last_sent_pos = Some(pos);
                    let _ = event_tx.send(AudioEvent::StateChanged {
                        gen_id: active_gen,
                        is_playing: !s.is_paused(),
                        position_secs: pos,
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
                        let _ = event_tx.send(AudioEvent::Error {
                            gen_id: active_gen,
                            message: format!("Không tua được bài này: {err:?}"),
                        });
                    } else {
                        let pos = clamped.as_secs();
                        last_sent_pos = Some(pos);
                        let _ = event_tx.send(AudioEvent::StateChanged {
                            gen_id: active_gen,
                            is_playing: !s.is_paused(),
                            position_secs: pos,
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
                drop(output_stream.take());
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(old) = sink.take() {
                    old.stop();
                }
                drop(output_stream.take());
                break;
            }
        }

        if active_track && last_tick.elapsed() >= Duration::from_millis(250) {
            last_tick = Instant::now();
            let track_finished = sink.as_ref().is_some_and(Sink::empty);
            if track_finished {
                active_track = false;
                last_sent_pos = None;
                if let Some(old) = sink.take() {
                    old.stop();
                }
                // Release WASAPI device when playback ends so idle tray app holds no dead stream.
                output_stream = None;
                let _ = event_tx.send(AudioEvent::TrackEnded { gen_id: active_gen });
            } else if let Some(s) = &sink
                && !s.is_paused()
            {
                let pos = s.get_pos().as_secs();
                // Emit UI updates only when the displayed second changes to avoid idle tiny-skia redraws.
                if last_sent_pos != Some(pos) {
                    last_sent_pos = Some(pos);
                    let _ = event_tx.send(AudioEvent::StateChanged {
                        gen_id: active_gen,
                        is_playing: true,
                        position_secs: pos,
                        duration_secs: track_duration_secs,
                    });
                }
            }
        }
    }
}

/// Opens the current default Windows WASAPI output device, decodes `path`,
/// and begins playback at `volume`.
///
/// # Errors
/// Returns [`AppError::Io`] if `path` cannot be opened, or [`AppError::Audio`]
/// if the audio device is unavailable, the file cannot be decoded, or creating
/// the playback sink fails.
fn open_and_play_track(
    path: &Path,
    volume: f32,
) -> Result<(OutputStream, rodio::OutputStreamHandle, Sink, u64), AppError> {
    let file = File::open(path)
        .map_err(|e| AppError::io(format!("mở file '{}'", path.display()), e))?;
    let source = Decoder::new(BufReader::new(file))
        .map_err(|e| AppError::Audio(format!("giải mã '{}': {e}", path.display())))?;
    let detected = source.total_duration().map(|d| d.as_secs()).unwrap_or(0);
    let (stream, stream_handle) = OutputStream::try_default()
        .map_err(|e| AppError::Audio(format!("Không mở được thiết bị loa Windows: {e}")))?;
    let sink = Sink::try_new(&stream_handle)
        .map_err(|e| AppError::Audio(format!("tạo audio sink: {e}")))?;
    sink.set_volume(volume);
    sink.append(source);
    sink.play();
    Ok((stream, stream_handle, sink, detected))
}
