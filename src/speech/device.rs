//! CPAL input and output callbacks only touch bounded queues and atomics.
//! Device negotiation, resampling for playback and base64 encoding happen
//! away from both the real-time threads and the GPUI window thread.
use super::pcm::{CHUNK, Capture, Playback, RATE, Resampler};
use anyhow::{Context, Result, bail, ensure};
use async_channel::Sender;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use crossbeam_queue::ArrayQueue;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};

pub enum Command {
    Play(Playback),
    Clear,
    Mute(bool),
    Finish,
}
pub enum Event {
    Ready,
    Audio(String),
    Played(String),
    Finished,
    Error(String),
}
pub struct Devices {
    tx: SyncSender<Command>,
    closed: Arc<AtomicBool>,
}
impl Drop for Devices {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}

impl Devices {
    pub fn open(call: bool, simulated: bool) -> Result<(Self, async_channel::Receiver<Event>)> {
        let (tx, rx) = mpsc::sync_channel(40);
        let (events, stream) = async_channel::bounded(40);
        let closed = Arc::new(AtomicBool::new(false));
        let stop = closed.clone();
        std::thread::Builder::new()
            .name("ait-speech".into())
            .spawn(move || {
                let result = if simulated {
                    #[cfg(all(unix, feature = "ui-smoke"))]
                    {
                        simulate(call, &rx, &events)
                    }
                    #[cfg(not(all(unix, feature = "ui-smoke")))]
                    {
                        Err(anyhow::anyhow!("Simulated device unavailable"))
                    }
                } else {
                    run(call, &rx, &events, &stop)
                };
                if let Err(e) = result {
                    let _ = events.try_send(Event::Error(e.to_string()));
                }
            })?;
        Ok((Self { tx, closed }, stream))
    }

    pub fn send(&self, cmd: Command) -> Result<()> {
        self.tx
            .try_send(cmd)
            .map_err(|_| anyhow::anyhow!("The audio device stopped responding."))
    }
}

// The opt-in window tests never initialize CPAL, request microphone permission
// or send sound to a real device. The actual daemon still handles all events.
#[cfg(all(unix, feature = "ui-smoke"))]
fn simulate(call: bool, rx: &Receiver<Command>, events: &Sender<Event>) -> Result<()> {
    emit(events, Event::Ready)?;
    let bytes = (0..CHUNK)
        .flat_map(|i| {
            let wave = (i as f32 * std::f32::consts::TAU * 440. / RATE as f32).sin();
            ((wave * 5000.) as i16).to_le_bytes()
        })
        .collect::<Vec<_>>();
    emit(events, Event::Audio(STANDARD.encode(bytes)))?;
    if call {
        // An explicit pause gives the daemon a complete voice turn.
        let quiet = STANDARD.encode([0; CHUNK * 2]);
        for _ in 0..8 {
            emit(events, Event::Audio(quiet.clone()))?;
        }
    }
    while let Ok(command) = rx.recv() {
        match command {
            Command::Play(block) => emit(events, Event::Played(block.id))?,
            Command::Finish => {
                emit(events, Event::Finished)?;
                break;
            }
            _ => {}
        }
    }
    Ok(())
}

fn emit(tx: &Sender<Event>, event: Event) -> Result<()> {
    tx.try_send(event)
        .map_err(|_| anyhow::anyhow!("Audio input fell behind. Try again."))
}

struct Input {
    samples: ArrayQueue<i16>,
    blocked: AtomicBool,
    failed: AtomicBool,
}
impl Input {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            samples: ArrayQueue::new(RATE as usize * 2),
            blocked: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        })
    }

    fn stream<T: SizedSample>(
        self: &Arc<Self>,
        device: &Device,
        config: &StreamConfig,
    ) -> Result<Stream>
    where
        f32: FromSample<T>,
    {
        let input = self.clone();
        let shared = self.clone();
        let mut converter = Capture::new(config.sample_rate.0, usize::from(config.channels));
        let stream = device.build_input_stream(
            config,
            move |samples: &[T], _| {
                if input.blocked.load(Ordering::Acquire) {
                    return;
                }
                converter.convert(samples, |sample| {
                    if input.samples.push(sample).is_err() {
                        input.failed.store(true, Ordering::Release);
                    }
                });
            },
            move |_| shared.failed.store(true, Ordering::Release),
            None,
        )?;
        Ok(stream)
    }

    fn open(self: &Arc<Self>) -> Result<Stream> {
        let device = cpal::default_host()
            .default_input_device()
            .context("No default microphone is available.")?;
        let format = device
            .default_input_config()
            .context("Cannot open the default microphone.")?;
        let config = format.config();
        check_config(&config)?;
        let stream = match format.sample_format() {
            SampleFormat::F32 => self.stream::<f32>(&device, &config),
            SampleFormat::I16 => self.stream::<i16>(&device, &config),
            SampleFormat::U16 => self.stream::<u16>(&device, &config),
            SampleFormat::I32 => self.stream::<i32>(&device, &config),
            SampleFormat::F64 => self.stream::<f64>(&device, &config),
            _ => bail!("Unsupported microphone format."),
        }
        .context("Cannot open the microphone. Check the system’s microphone permission.")?;
        stream.play().context("Cannot start the microphone.")?;
        Ok(stream)
    }

    fn mute(&self, muted: bool) {
        if !self.blocked.swap(muted, Ordering::AcqRel) && muted {
            while self.samples.pop().is_some() {}
        }
    }

    fn send(&self, tx: &Sender<Event>, flush: bool) -> Result<()> {
        while self.samples.len() >= CHUNK || (flush && !self.samples.is_empty()) {
            let mut bytes = Vec::with_capacity(CHUNK * 2);
            for _ in 0..CHUNK {
                if let Some(value) = self.samples.pop() {
                    bytes.extend(value.to_le_bytes());
                } else {
                    break;
                }
            }
            if !bytes.is_empty() {
                emit(tx, Event::Audio(STANDARD.encode(bytes)))?;
            }
        }
        Ok(())
    }
}

fn check_config(config: &StreamConfig) -> Result<()> {
    ensure!(
        (8_000..=192_000).contains(&config.sample_rate.0) && (1..=32).contains(&config.channels),
        "Unsupported device channel count or sample rate."
    );
    Ok(())
}

struct Output {
    samples: ArrayQueue<(f32, u64)>,
    played: ArrayQueue<(u64, Instant)>,
    failed: AtomicBool,
}
impl Output {
    fn new(rate: u32) -> Arc<Self> {
        Arc::new(Self {
            samples: ArrayQueue::new(rate as usize * 8),
            played: ArrayQueue::new(64),
            failed: AtomicBool::new(false),
        })
    }

    fn stream<T: SizedSample + FromSample<f32>>(
        self: &Arc<Self>,
        device: &Device,
        config: &StreamConfig,
    ) -> Result<Stream> {
        let output = self.clone();
        let error = self.clone();
        let channels = usize::from(config.channels);
        let rate = f64::from(config.sample_rate.0);
        let stream = device.build_output_stream(
            config,
            move |data: &mut [T], info| {
                let timestamp = info.timestamp();
                let delay = timestamp
                    .playback
                    .duration_since(&timestamp.callback)
                    .unwrap_or_default()
                    .min(Duration::from_secs(2));
                let start = Instant::now() + delay;
                for (index, frame) in data.chunks_mut(channels).enumerate() {
                    let (sample, serial) = output.samples.pop().unwrap_or_default();
                    frame.fill(T::from_sample(sample));
                    if serial != 0 {
                        let end = start + Duration::from_secs_f64((index + 1) as f64 / rate);
                        if output.played.push((serial, end)).is_err() {
                            output.failed.store(true, Ordering::Release);
                        }
                    }
                }
            },
            move |_| error.failed.store(true, Ordering::Release),
            None,
        )?;
        Ok(stream)
    }
}

struct Speaker {
    output: Arc<Output>,
    _stream: Stream,
    rate: u32,
    serial: u64,
    converter: Resampler,
    awaiting: VecDeque<(u64, String)>,
    scheduled: VecDeque<(Instant, String)>,
}

impl Speaker {
    fn open() -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("No audio output device is available.")?;
        let format = device.default_output_config()?;
        let config = format.config();
        check_config(&config)?;
        let rate = config.sample_rate.0;
        let output = Output::new(rate);
        let stream = match format.sample_format() {
            SampleFormat::F32 => output.stream::<f32>(&device, &config),
            SampleFormat::I16 => output.stream::<i16>(&device, &config),
            SampleFormat::U16 => output.stream::<u16>(&device, &config),
            SampleFormat::I32 => output.stream::<i32>(&device, &config),
            SampleFormat::F64 => output.stream::<f64>(&device, &config),
            _ => bail!("Unsupported speaker format."),
        }?;
        stream.play()?;
        Ok(Self {
            output,
            _stream: stream,
            rate,
            serial: 0,
            converter: Default::default(),
            awaiting: VecDeque::new(),
            scheduled: VecDeque::new(),
        })
    }
    fn play(&mut self, block: Playback) -> Result<()> {
        let mut frames = Vec::new();
        self.converter.play(&block, self.rate, |v| frames.push(v));
        if frames.is_empty() {
            frames.push(0.0);
        }
        self.serial += 1;
        let len = frames.len();
        for (i, v) in frames.into_iter().enumerate() {
            let marker = if i + 1 == len { self.serial } else { 0 };
            ensure!(
                self.output.samples.push((v, marker)).is_ok(),
                "The audio output queue is full."
            );
        }
        self.awaiting.push_back((self.serial, block.id));
        Ok(())
    }
    fn clear(&mut self) {
        while self.output.samples.pop().is_some() {}
        self.awaiting.clear();
        self.scheduled.clear();
        self.converter = Resampler::default();
    }
    fn acknowledge(&mut self, tx: &Sender<Event>) -> Result<bool> {
        ensure!(
            !self.output.failed.load(Ordering::Acquire),
            "The speaker was disconnected."
        );
        while let Some((serial, end)) = self.output.played.pop() {
            if self
                .awaiting
                .front()
                .is_some_and(|(expected, _)| *expected == serial)
                && let Some((_, id)) = self.awaiting.pop_front()
            {
                self.scheduled.push_back((end, id));
            }
        }
        while self
            .scheduled
            .front()
            .is_some_and(|(end, _)| *end <= Instant::now())
        {
            if let Some((_, id)) = self.scheduled.pop_front() {
                emit(tx, Event::Played(id))?;
            }
        }
        Ok(!self.awaiting.is_empty() || !self.scheduled.is_empty())
    }
}

fn run(call: bool, rx: &Receiver<Command>, tx: &Sender<Event>, stop: &AtomicBool) -> Result<()> {
    let mut speaker = if call { Some(Speaker::open()?) } else { None };
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let input = Input::new();
    let mic = input.open()?;
    let mut muted = false;
    let mut resume = Instant::now();
    emit(tx, Event::Ready)?;
    while !stop.load(Ordering::Acquire) {
        match rx.recv_timeout(Duration::from_millis(12)) {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Command::Mute(value)) => muted = value,
            Ok(Command::Clear) => {
                if let Some(output) = &mut speaker {
                    output.clear();
                }
            }
            Ok(Command::Play(block)) => {
                if let Some(output) = &mut speaker {
                    output.play(block)?;
                }
            }
            Ok(Command::Finish) => {
                drop(mic);
                input.send(tx, true)?;
                return emit(tx, Event::Finished);
            }
        }
        ensure!(
            !input.failed.load(Ordering::Acquire),
            "The microphone was disconnected or audio input fell behind."
        );
        // A hardware loopback or laptop speakers should never feed the agent
        // its own spoken response. Resume the mic after the playback tail.
        if let Some(output) = &mut speaker
            && output.acknowledge(tx)?
        {
            resume = Instant::now() + Duration::from_millis(120);
        }
        input.mute(muted || Instant::now() < resume);
        if !input.blocked.load(Ordering::Acquire) {
            input.send(tx, false)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_flushes_the_last_partial_packet_and_muting_discards_pending_input() {
        let input = Input::new();
        let (tx, rx) = async_channel::bounded(4);
        input.samples.push(i16::MIN).unwrap();
        input.mute(true);
        input.mute(false);
        for _ in 0..CHUNK + 2 {
            input.samples.push(2048).unwrap();
        }
        input.send(&tx, false).unwrap();
        let Event::Audio(first) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(STANDARD.decode(first).unwrap().len(), CHUNK * 2);
        assert!(rx.is_empty());
        input.send(&tx, true).unwrap();
        let Event::Audio(last) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(last, "AAgACA==");
    }
}
