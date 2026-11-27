use crate::events::UiEvent;
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, mpsc};

const TARGET_RATE: usize = 16_000;
// 100 ms blocks keep the pause detector and the level meter responsive.
const BLOCK_SAMPLES: usize = TARGET_RATE / 10;

#[cfg(windows)]
pub fn run_system_loopback(
    stop: Arc<AtomicBool>,
    audio_tx: SyncSender<Vec<f32>>,
    events: mpsc::Sender<UiEvent>,
) -> Result<()> {
    use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat, initialize_mta};

    let com_result = initialize_mta();
    if com_result.is_err() {
        anyhow::bail!(
            "could not initialize Windows audio (HRESULT 0x{:08X})",
            com_result.0 as u32
        );
    }
    struct ComApartmentGuard;
    impl Drop for ComApartmentGuard {
        fn drop(&mut self) {
            wasapi::deinitialize();
        }
    }
    // Declared before all WASAPI objects so those objects are dropped first.
    let _com_apartment = ComApartmentGuard;

    let device = DeviceEnumerator::new()
        .context("could not enumerate Windows audio devices")?
        .get_default_device(Direction::Render)
        .context("could not find the default playback device")?;
    let mut client = device.get_iaudioclient().context("could not open the playback audio endpoint")?;
    let format = WaveFormat::new(32, 32, SampleType::Float, TARGET_RATE, 1, None);
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: 500_000,
    };
    // A render endpoint plus Capture direction tells WASAPI to use system loopback.
    client
        .initialize_client(&format, Direction::Capture, mode, None)
        .context("could not start shared-mode system audio loopback")?;
    let event = client.set_get_eventhandle().context("could not create the audio event handle")?;
    let capture = client.get_audiocaptureclient().context("could not open the audio capture stream")?;
    client.start_stream().context("could not start capturing system audio")?;
    let _ = events.send(UiEvent::Status("Listening to PC audio".to_owned()));

    let mut pending = Vec::<f32>::with_capacity(BLOCK_SAMPLES * 2);
    let mut queue_warning_sent = false;
    while !stop.load(Ordering::Relaxed) {
        // Timeouts are expected when no sound is playing; other capture errors are
        // discovered by get_next_packet_size/read_from_device_to_deque below.
        let _ = event.wait_for_event(250);
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let packet_frames = capture
                .get_next_packet_size()
                .context("could not inspect the next Windows audio packet")?;
            let Some(frames) = packet_frames else { break };
            if frames == 0 {
                break;
            }
            let mut bytes = VecDeque::<u8>::new();
            capture
                .read_from_device_to_deque(&mut bytes)
                .context("could not read a Windows audio packet")?;
            while bytes.len() >= 4 {
                let sample = f32::from_le_bytes([
                    bytes.pop_front().unwrap_or(0),
                    bytes.pop_front().unwrap_or(0),
                    bytes.pop_front().unwrap_or(0),
                    bytes.pop_front().unwrap_or(0),
                ]);
                pending.push(if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 });
            }
        }

        while pending.len() >= BLOCK_SAMPLES {
            let block: Vec<f32> = pending.drain(..BLOCK_SAMPLES).collect();
            let rms = (block.iter().map(|sample| sample * sample).sum::<f32>() / block.len() as f32).sqrt();
            let _ = events.send(UiEvent::AudioLevel(rms.clamp(0.0, 1.0)));
            match audio_tx.try_send(block) {
                Ok(()) => queue_warning_sent = false,
                Err(mpsc::TrySendError::Full(_)) => {
                    if !queue_warning_sent {
                        let _ = events.send(UiEvent::Status(
                            "Audio queue is full; the translation engine has stopped reading audio".to_owned(),
                        ));
                        queue_warning_sent = true;
                    }
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    let _ = client.stop_stream();
                    return Ok(());
                }
            }
        }
    }

    let _ = client.stop_stream();
    drop(audio_tx);
    Ok(())
}

#[cfg(not(windows))]
pub fn run_system_loopback(
    _stop: Arc<AtomicBool>,
    _audio_tx: SyncSender<Vec<f32>>,
    _events: mpsc::Sender<UiEvent>,
) -> Result<()> {
    anyhow::bail!("Salin's system-audio capture currently requires Windows 10 or 11")
}

