// SPDX-License-Identifier: MIT
use crate::library::SmbReader;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use jarvis_plugin_sdk::{Value, json, process::HostLink};
use std::{
    io,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use symphonia::core::{
    audio::SampleBuffer,
    codecs::DecoderOptions,
    errors::Error as DecodeError,
    formats::{FormatOptions, SeekMode, SeekTo},
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
    units::Time,
};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, ChildStdin, Command},
    sync::mpsc,
};
const CHUNK_FRAMES: usize = 960; // 20ms at 48 kHz, well below host frame limit
const HOST_TIMEOUT: Duration = Duration::from_secs(3);

pub enum Frame {
    Start { pos: f64, duration: f64 },
    Pcm(Vec<u8>),
    End(Result<(), String>),
}
struct Resample {
    rate: u32,
    input_index: u64,
    next_num: u64,
    prev: Option<[f32; 2]>,
    output: Vec<u8>,
}
impl Resample {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            input_index: 0,
            next_num: 0,
            prev: None,
            output: Vec::with_capacity(CHUNK_FRAMES * 4),
        }
    }
    fn feed(
        &mut self,
        frame: [f32; 2],
        mut emit: impl FnMut(Vec<u8>) -> Result<(), String>,
    ) -> Result<(), String> {
        let idx = self.input_index;
        let cur_pos = idx * 48000;
        if let Some(prev) = self.prev {
            while self.next_num <= cur_pos {
                let base = (idx - 1) * 48000;
                let frac = (self.next_num.saturating_sub(base) as f32 / 48000.0).clamp(0.0, 1.0);
                self.emit(
                    [
                        prev[0] + (frame[0] - prev[0]) * frac,
                        prev[1] + (frame[1] - prev[1]) * frac,
                    ],
                    &mut emit,
                )?;
                self.next_num += self.rate as u64;
            }
        } else {
            self.emit(frame, &mut emit)?;
            self.next_num += self.rate as u64;
        }
        self.prev = Some(frame);
        self.input_index += 1;
        Ok(())
    }
    fn emit(
        &mut self,
        v: [f32; 2],
        emit: &mut impl FnMut(Vec<u8>) -> Result<(), String>,
    ) -> Result<(), String> {
        for x in v {
            let sample = if x.is_finite() {
                (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
            } else {
                0
            };
            self.output.extend_from_slice(&sample.to_le_bytes());
        }
        if self.output.len() >= CHUNK_FRAMES * 4 {
            emit(std::mem::replace(
                &mut self.output,
                Vec::with_capacity(CHUNK_FRAMES * 4),
            ))?;
        }
        Ok(())
    }
    fn finish(mut self, mut emit: impl FnMut(Vec<u8>) -> Result<(), String>) -> Result<(), String> {
        if let Some(last) = self.prev {
            let end = self.input_index * 48000;
            while self.next_num < end {
                self.emit(last, &mut emit)?;
                self.next_num += self.rate as u64;
            }
        }
        if !self.output.is_empty() {
            emit(self.output)?;
        }
        Ok(())
    }
}
pub fn decode(
    reader: SmbReader,
    ext: String,
    start: f64,
    tx: mpsc::Sender<Frame>,
    cancel: Arc<AtomicBool>,
) {
    let res = decode_inner(reader, ext, start, &tx, &cancel);
    if !cancel.load(Ordering::Acquire) {
        let _ = tx.blocking_send(Frame::End(res));
    }
}
fn decode_inner(
    reader: SmbReader,
    ext: String,
    start: f64,
    tx: &mpsc::Sender<Frame>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut hint = Hint::new();
    hint.with_extension(&ext);
    let source = MediaSourceStream::new(Box::new(reader), Default::default());
    let mut fmt = symphonia::default::get_probe()
        .format(
            &hint,
            source,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| "Формат файла не поддерживается")?
        .format;
    let track = fmt.default_track().ok_or("Нет звуковой дорожки")?;
    let id = track.id;
    let params = track.codec_params.clone();
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|_| "Аудиокодек не поддерживается")?;
    let duration = params
        .n_frames
        .zip(params.time_base)
        .map(|(f, b)| {
            let t = b.calc_time(f);
            t.seconds as f64 + t.frac
        })
        .or_else(|| {
            params
                .n_frames
                .zip(params.sample_rate)
                .map(|(f, r)| f as f64 / r as f64)
        })
        .unwrap_or(0.0);
    let mut pos = 0.0;
    if start > 0.0 {
        let seek = fmt
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time: Time::from(start),
                    track_id: Some(id),
                },
            )
            .map_err(|_| "Этот файл не поддерживает перемотку")?;
        decoder.reset();
        pos = params
            .time_base
            .map(|b| {
                let t = b.calc_time(seek.actual_ts);
                t.seconds as f64 + t.frac
            })
            .unwrap_or(start);
    }
    tx.blocking_send(Frame::Start { pos, duration })
        .map_err(|_| "Воспроизведение остановлено")?;
    let send = |data| {
        tx.blocking_send(Frame::Pcm(data))
            .map_err(|_| "Воспроизведение остановлено".to_owned())
    };
    let mut resampler: Option<Resample> = None;
    let mut bad = 0;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let packet = match fmt.next_packet() {
            Ok(p) => p,
            Err(DecodeError::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(_) => return Err("Поток повреждён или недоступен".into()),
        };
        if packet.track_id() != id {
            continue;
        }
        let audio = match decoder.decode(&packet) {
            Ok(a) => {
                bad = 0;
                a
            }
            Err(DecodeError::DecodeError(_)) if bad < 8 => {
                bad += 1;
                continue;
            }
            Err(_) => return Err("Ошибка декодирования аудио".into()),
        };
        let spec = *audio.spec();
        let channels = spec.channels.count();
        let rate = spec.rate;
        if channels == 0 || channels > 2 || !(8000..=192000).contains(&rate) {
            return Err("Поддерживаются моно и стерео 8–192 кГц".into());
        }
        if resampler.as_ref().is_some_and(|r| r.rate != rate) {
            return Err("Изменение частоты внутри файла не поддерживается".into());
        }
        let sampler = resampler.get_or_insert_with(|| Resample::new(rate));
        let mut buffer = SampleBuffer::<f32>::new(audio.capacity() as u64, spec);
        buffer.copy_interleaved_ref(audio);
        for f in buffer.samples().chunks_exact(channels) {
            sampler.feed([f[0], *f.get(1).unwrap_or(&f[0])], send)?;
        }
    }
    if let Some(r) = resampler {
        r.finish(send)?;
    } else {
        return Err("Нет воспроизводимых аудиоданных".into());
    }
    Ok(())
}

pub struct Output {
    host: HostLink,
    first: bool,
    dev: Option<String>,
    child: Option<Child>,
    pipe: Option<ChildStdin>,
}
impl Output {
    pub fn new(host: HostLink) -> Self {
        Self {
            host,
            first: true,
            dev: None,
            child: None,
            pipe: None,
        }
    }
    pub async fn data(&mut self, mut data: Vec<u8>, gain: &AtomicU32) -> Result<(), String> {
        let gain = f32::from_bits(gain.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        if gain < 0.999 {
            for b in data.chunks_exact_mut(2) {
                let i = i16::from_le_bytes([b[0], b[1]]);
                b.copy_from_slice(&((i as f32 * gain) as i16).to_le_bytes())
            }
        }
        let reply = self
            .host
            .call(
                "music.pcm",
                json!({"first":self.first,"pcm":B64.encode(&data)}),
                HOST_TIMEOUT,
            )
            .await
            .map_err(|_| "Плеер YaJarvis не принял PCM")?;
        self.first = false;
        self.output_reply(&reply, &data).await
    }
    async fn output_reply(&mut self, r: &Value, raw: &[u8]) -> Result<(), String> {
        let pcm = if let Some(s) = r.get("pcm").and_then(Value::as_str) {
            B64.decode(s).map_err(|_| "Некорректный ответ плеера")?
        } else if r.is_null() || r["active"] == false {
            raw.to_vec()
        } else {
            Vec::new()
        };
        if pcm.is_empty() {
            return Ok(());
        }
        let device = r
            .get("device")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() < 200 && !s.chars().any(char::is_control))
            .unwrap_or("default")
            .to_owned();
        if self.dev.as_ref() != Some(&device) || self.pipe.is_none() {
            self.close_child(false).await;
            // Only a fixed executable and structured arguments, no shell.
            #[cfg(not(target_os = "android"))]
            let mut command = {
                let exe = if std::path::Path::new("/usr/bin/aplay").is_file() {
                    "/usr/bin/aplay"
                } else {
                    "/opt/bin/aplay"
                };
                let mut command = Command::new(exe);
                command.args([
                    "-q", "-D", &device, "-t", "raw", "-f", "S16_LE", "-r", "48000", "-c", "2",
                ]);
                command
            };
            // Android has no aplay: the core installs mini1-pcm (mono S16_LE).
            #[cfg(target_os = "android")]
            let mut command = {
                let mut command = Command::new("/data/opt/jarvisd/mini1-pcm");
                command.arg("48000");
                command
            };
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| "Не удалось открыть ALSA на колонке")?;
            self.pipe = child.stdin.take();
            self.child = Some(child);
            self.dev = Some(device);
        }
        #[cfg(target_os = "android")]
        let pcm = to_mono(&pcm);
        let pipe = self.pipe.as_mut().ok_or("Нет аудиовыхода")?;
        tokio::time::timeout(HOST_TIMEOUT, pipe.write_all(&pcm))
            .await
            .map_err(|_| "Аудиовыход не отвечает")?
            .map_err(|_| "Аудиовыход отключился".into())
    }
    async fn close_child(&mut self, drain: bool) {
        self.pipe.take();
        if let Some(mut c) = self.child.take() {
            if !drain
                || tokio::time::timeout(Duration::from_secs(2), c.wait())
                    .await
                    .is_err()
            {
                let _ = c.kill().await;
            }
        }
    }
    pub async fn finish(&mut self, drain: bool) {
        for i in 0..if drain { 12 } else { 1 } {
            match self
                .host
                .call(
                    "music.pcm",
                    json!({"first":!drain&&i==0,"pcm":""}),
                    HOST_TIMEOUT,
                )
                .await
            {
                Ok(r) => {
                    if drain {
                        let _ = self.output_reply(&r, &[]).await;
                    }
                    if r["active"] != true {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        self.close_child(drain).await;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resamples_exact_second() {
        for rate in [32000, 44100, 48000, 96000] {
            let mut rs = Resample::new(rate);
            let mut bytes = 0;
            for _ in 0..rate {
                rs.feed([0.1, 0.1], |b| {
                    bytes += b.len();
                    Ok(())
                })
                .unwrap();
            }
            rs.finish(|b| {
                bytes += b.len();
                Ok(())
            })
            .unwrap();
            assert_eq!(bytes, 48000 * 4);
        }
    }
}

/// `mini1-pcm` on an Android Station takes mono: mix stereo S16_LE down.
#[cfg(any(target_os = "android", test))]
fn to_mono(stereo: &[u8]) -> Vec<u8> {
    stereo
        .chunks_exact(4)
        .flat_map(|frame| {
            let left = i16::from_le_bytes([frame[0], frame[1]]) as i32;
            let right = i16::from_le_bytes([frame[2], frame[3]]) as i32;
            (((left + right) / 2) as i16).to_le_bytes()
        })
        .collect()
}


#[cfg(test)]
mod android_pcm_tests {
    use super::to_mono;

    #[test]
    fn mono_mix_preserves_length_and_sign_without_overflow() {
        let frames: [(i16, i16); 4] = [(32767, 32767), (-32768, -32768), (1000, -1000), (2000, 1000)];
        let input: Vec<u8> = frames.iter().flat_map(|(l,r)| l.to_le_bytes().into_iter().chain(r.to_le_bytes())).collect();
        let mono = to_mono(&input);
        let samples: Vec<i16> = mono.chunks_exact(2).map(|p| i16::from_le_bytes([p[0],p[1]])).collect();
        assert_eq!(samples, [32767, -32768, 0, 1500]);
        assert_eq!(mono.len(), input.len()/2);
    }
}
