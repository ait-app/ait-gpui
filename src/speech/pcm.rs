//! Mono PCM16 at the daemon boundary. Carry fractional samples across device
//! callbacks so a 44.1 kHz device doesn't drift against a 24 kHz conversation.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cpal::{FromSample, Sample};
use serde_json::Value;

pub const RATE: u32 = 24_000;
pub const FORMAT: &str = "audio/pcm;rate=24000;bits=16;channels=1";
pub const CHUNK: usize = 1920;

pub struct Capture {
    rate: u32,
    channels: usize,
    phase: u32,
    sum: f32,
}

impl Capture {
    pub fn new(rate: u32, channels: usize) -> Self {
        Self {
            rate,
            channels,
            phase: 0,
            sum: 0.0,
        }
    }

    pub fn convert<T: Sample>(&mut self, input: &[T], mut emit: impl FnMut(i16))
    where
        f32: FromSample<T>,
    {
        for frame in input.chunks_exact(self.channels) {
            let mono =
                frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / self.channels as f32;
            let mut remaining = RATE;
            while remaining > 0 {
                let units = remaining.min(self.rate - self.phase);
                self.sum += mono * units as f32;
                self.phase += units;
                remaining -= units;
                if self.phase == self.rate {
                    emit((self.sum / self.rate as f32 * 32768.).round() as i16);
                    self.phase = 0;
                    self.sum = 0.;
                }
            }
        }
    }
}

pub struct Playback {
    pub id: String,
    pub rate: u32,
    pub samples: Vec<i16>,
}

impl Playback {
    /// Ait splits output into at most 24,000 bytes, each with a playback id.
    pub fn parse(data: &Value) -> Option<Self> {
        let id = data["id"].as_str()?;
        let encoded = data["audio"].as_str()?;
        if id.is_empty()
            || id.len() > 256
            || data["isVoiceMode"] != true
            || encoded.is_empty()
            || encoded.len() > 32_000
        {
            return None;
        }
        let mut format = data["format"].as_str()?.split(';').map(str::trim);
        if !matches!(format.next()?, "audio/pcm" | "pcm") {
            return None;
        }
        let mut rate = None;
        for property in format {
            match property {
                "bits=16" | "channels=1" => {}
                _ if rate.is_none() => {
                    rate = Some(property.strip_prefix("rate=")?.parse::<u32>().ok()?)
                }
                _ => return None,
            }
        }
        let rate = rate.unwrap_or(RATE);
        if !matches!(rate, 8000 | 16000 | 22050 | 24000 | 44100 | 48000) {
            return None;
        }
        let bytes = STANDARD.decode(encoded).ok()?;
        if !bytes.len().is_multiple_of(2) || bytes.is_empty() {
            return None;
        }
        let samples = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(i16::from_le_bytes)
            .collect();
        Some(Self {
            id: id.to_owned(),
            rate,
            samples,
        })
    }
}

#[derive(Default)]
pub struct Resampler {
    previous: f32,
    source: u32,
    phase: u32,
}

impl Resampler {
    pub fn play(&mut self, block: &Playback, destination: u32, mut emit: impl FnMut(f32)) {
        if block.rate != self.source {
            self.source = block.rate;
            self.phase = 0;
            self.previous = block.samples[0] as f32 / 32768.0;
        }
        for sample in &block.samples {
            let value = *sample as f32 / 32768.0;
            while self.phase < destination {
                let mix = (self.phase + self.source).min(destination) as f32 / destination as f32;
                emit((value - self.previous).mul_add(mix, self.previous));
                self.phase += self.source;
            }
            self.phase -= destination;
            self.previous = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn input_mixes_channels_and_handles_fractional_rate_across_callbacks() {
        let mut capture = Capture::new(44100, 2);
        let input = [1.0_f32, 0.0].repeat(44100);
        let mut samples = Vec::new();
        for frame in input.chunks(254) {
            capture.convert(frame, |value| samples.push(value));
        }
        assert_eq!(samples.len(), RATE as usize);
        assert!(samples.iter().all(|s| *s == 16384));
        let mut slow = Capture::new(8000, 1);
        let mut samples = Vec::new();
        slow.convert(&[i16::MIN, i16::MAX], |v| samples.push(v));
        assert_eq!(
            samples,
            [i16::MIN, i16::MIN, i16::MIN, i16::MAX, i16::MAX, i16::MAX]
        );
    }

    #[test]
    fn only_valid_in_call_pcm_is_accepted_for_playback() {
        let mut event = json!({"id":"chunk","audio":"AAgACA==","format":FORMAT,"isVoiceMode":true});
        let mut audio = Playback::parse(&event).unwrap();
        assert_eq!(audio.samples, vec![2048, 2048]);
        let mut playback = Resampler::default();
        let mut output = Vec::new();
        audio.samples = vec![2048; 800];
        for _ in 0..30 {
            playback.play(&audio, 44100, |v| output.push(v));
        }
        assert_eq!(output.len(), 44100);
        assert!(output.iter().all(|v| *v == 0.0625));
        event["format"] = json!("audio/pcm;channels=2");
        assert!(Playback::parse(&event).is_none());
        event["format"] = json!(FORMAT);
        event["audio"] = json!("AA==");
        assert!(Playback::parse(&event).is_none());
        event["audio"] = json!("AAA=");
        event["isVoiceMode"] = json!(false);
        assert!(Playback::parse(&event).is_none());
    }
}
