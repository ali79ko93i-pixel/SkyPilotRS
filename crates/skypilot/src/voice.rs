use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use hound::{SampleFormat, WavSpec, WavWriter};
use reqwest::multipart;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

pub struct VoiceRecorder {
    samples: Arc<Mutex<Vec<i16>>>,
    sample_rate: u32,
    _stream: cpal::Stream,
}

impl VoiceRecorder {
    pub fn start() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| "لم يتم العثور على ميكروفون متصل".to_string())?;
        let cfg = device
            .default_input_config()
            .map_err(|e| format!("mic config: {e}"))?;

        let sample_rate = cfg.sample_rate().0;
        let channels = cfg.channels() as usize;
        let buf: Arc<Mutex<Vec<i16>>> = Arc::new(Mutex::new(Vec::new()));
        let buf_clone = buf.clone();

        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &cfg.into(),
                move |data: &[f32], _| {
                    if let Ok(mut out) = buf_clone.lock() {
                        for frame in data.chunks(channels) {
                            let s = (frame[0].clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                            out.push(s);
                        }
                    }
                },
                |_| {},
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                &cfg.into(),
                move |data: &[i16], _| {
                    if let Ok(mut out) = buf_clone.lock() {
                        for frame in data.chunks(channels) {
                            out.push(frame[0]);
                        }
                    }
                },
                |_| {},
                None,
            ),
            other => return Err(format!("Unsupported mic sample format: {other:?}")),
        }
        .map_err(|e| format!("build_input_stream: {e}"))?;

        stream.play().map_err(|e| format!("stream play: {e}"))?;

        Ok(Self {
            samples: buf,
            sample_rate,
            _stream: stream,
        })
    }

    pub fn stop_to_wav_bytes(self) -> Result<Vec<u8>, String> {
        let samples = self
            .samples
            .lock()
            .map_err(|_| "lock poisoned".to_string())?
            .clone();
        drop(self._stream);

        if samples.is_empty() {
            return Err("التسجيل فارغ".to_string());
        }

        // Downsample linearly to 16 kHz mono WAV for fast Whisper upload
        let target_sr = 16_000u32;
        let ratio = self.sample_rate as f64 / target_sr as f64;
        let out_len = (samples.len() as f64 / ratio).floor() as usize;
        let mut cursor = Cursor::new(Vec::new());
        let spec = WavSpec {
            channels: 1,
            sample_rate: target_sr,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        {
            let mut writer =
                WavWriter::new(&mut cursor, spec).map_err(|e| format!("wav writer: {e}"))?;
            for i in 0..out_len {
                let idx = ((i as f64) * ratio).floor() as usize;
                let s = samples[idx.min(samples.len() - 1)];
                writer.write_sample(s).map_err(|e| format!("wav write: {e}"))?;
            }
            writer.finalize().map_err(|e| format!("wav finalize: {e}"))?;
        }
        Ok(cursor.into_inner())
    }
}

pub async fn transcribe_wav(
    base_url: &str,
    api_key: &str,
    model: &str,
    wav_bytes: Vec<u8>,
) -> Result<String, String> {
    if api_key.trim().is_empty() {
        return Err("أدخل مفتاح STT API أولاً في الإعدادات".to_string());
    }
    let client = reqwest::Client::new();
    let part = multipart::Part::bytes(wav_bytes)
        .file_name("voice.wav")
        .mime_str("audio/wav")
        .map_err(|e| format!("mime: {e}"))?;
    let form = multipart::Form::new()
        .part("file", part)
        .text("model", model.trim().to_string());

    let url = format!("{}/audio/transcriptions", base_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .bearer_auth(api_key.trim())
        .multipart(form)
        .send()
        .await
        .map_err(|e| format!("STT HTTP error: {e}"))?;
    let status = resp.status();
    let val: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("STT JSON error ({status}): {e}"))?;
    if !status.is_success() {
        return Err(format!("STT HTTP {status}: {val}"));
    }
    val.get("text")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .ok_or_else(|| format!("STT missing text field: {val}"))
}
