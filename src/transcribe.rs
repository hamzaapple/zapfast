//! Free offline voice message transcription via `whisper.cpp` (GGML), plus
//! optional cloud turbo transcription via Groq's free-tier Whisper API.
//!
//! Audio is decoded purely in Rust (`voice::decode` for WhatsApp OGG/Opus,
//! falling back to `rodio::Decoder` for MP3/M4A/WAV) and downsampled to 16 kHz
//! mono 16-bit PCM WAV — zero ffmpeg or external tools required.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use rodio::Source;

use crate::settings::WhisperModel;

const WHISPER_BIN_ZIP_URL: &str =
    "https://github.com/ggml-org/whisper.cpp/releases/download/v1.8.3/whisper-bin-x64.zip";

const REQUIRED_DLLS: &[&str] = &["whisper.dll", "ggml.dll", "ggml-base.dll", "ggml-cpu.dll"];

static DOWNLOAD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn download_lock() -> &'static Mutex<()> {
    DOWNLOAD_LOCK.get_or_init(|| Mutex::new(()))
}

pub fn model_filename(model: WhisperModel) -> &'static str {
    match model {
        WhisperModel::Base => "ggml-base-q5_1.bin",
        WhisperModel::Small => "ggml-small-q5_1.bin",
        WhisperModel::LargeV3Turbo => "ggml-large-v3-turbo-q5_0.bin",
    }
}

pub fn model_label(model: WhisperModel) -> &'static str {
    match model {
        WhisperModel::Base => "Base (60 MB)",
        WhisperModel::Small => "Small (190 MB)",
        WhisperModel::LargeV3Turbo => "Large-v3-Turbo (574 MB)",
    }
}

fn model_url(model: WhisperModel) -> &'static str {
    match model {
        WhisperModel::Base => {
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base-q5_1.bin"
        }
        WhisperModel::Small => {
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin"
        }
        WhisperModel::LargeV3Turbo => {
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin"
        }
    }
}

fn build_http_client(timeout: Option<Duration>) -> Result<reqwest::blocking::Client, String> {
    crate::proxy::https_ready();
    let mut builder = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .user_agent("ZapFast/0.22.6");
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    if let Some(proxy) = crate::proxy::reqwest_proxy() {
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|err| format!("HTTP client error: {err}"))
}

/// Decodes a WhatsApp voice message (OGG/Opus) or audio file (MP3/M4A/WAV)
/// into 16 kHz mono 16-bit PCM WAV bytes suitable for `whisper-cli`.
pub fn decode_to_wav_16k(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|err| format!("Could not read audio file: {err}"))?;
    let mono_16k: Vec<f32> = if let Ok(samples_48k) = crate::voice::decode(&bytes) {
        // Exact 3:1 integer downsample from 48 kHz Opus to 16 kHz.
        samples_48k
            .chunks(3)
            .map(|chunk| chunk.iter().copied().sum::<f32>() / chunk.len() as f32)
            .collect()
    } else {
        let file =
            std::fs::File::open(path).map_err(|err| format!("Could not open audio file: {err}"))?;
        let decoder = rodio::Decoder::try_from(file)
            .map_err(|err| format!("Could not decode audio: {err}"))?;
        let channels = decoder.channels().get().max(1) as usize;
        let rate = decoder.sample_rate().get().max(1) as usize;
        // Bound decoded audio to 30 minutes to stay memory-safe.
        let max_samples = rate.saturating_mul(channels).saturating_mul(30 * 60);
        let interleaved: Vec<f32> = decoder.take(max_samples).collect();
        let mono: Vec<f32> = if channels == 1 {
            interleaved
        } else {
            interleaved
                .chunks(channels)
                .map(|frame| frame.iter().copied().sum::<f32>() / frame.len() as f32)
                .collect()
        };
        resample_linear(&mono, rate, 16_000)
    };
    if mono_16k.is_empty() {
        return Err("Audio file is empty".to_owned());
    }
    Ok(encode_wav_pcm16(&mono_16k, 16_000))
}

fn resample_linear(samples: &[f32], src_rate: usize, dst_rate: usize) -> Vec<f32> {
    if samples.is_empty() || src_rate == dst_rate {
        return samples.to_vec();
    }
    let out_len = ((samples.len() as u64 * dst_rate as u64) / src_rate as u64).max(1) as usize;
    let ratio = src_rate as f64 / dst_rate as f64;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos as usize;
        let frac = (pos - idx as f64) as f32;
        let a = samples.get(idx).copied().unwrap_or(0.0);
        let b = samples.get(idx + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
    }
    out
}

fn encode_wav_pcm16(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36_u32.saturating_add(data_bytes);
    let byte_rate = sample_rate * 2;
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes()); // PCM chunk size
    wav.extend_from_slice(&1_u16.to_le_bytes()); // AudioFormat = PCM
    wav.extend_from_slice(&1_u16.to_le_bytes()); // NumChannels = Mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes()); // BlockAlign
    wav.extend_from_slice(&16_u16.to_le_bytes()); // BitsPerSample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        let pcm = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }
    wav
}

fn stream_download(
    url: &str,
    dest: &Path,
    label: &str,
    on_status: &impl Fn(String),
) -> Result<(), String> {
    let client = build_http_client(None)?;
    let mut resp = client
        .get(url)
        .send()
        .map_err(|err| format!("Download failed: {err}"))?;
    if !resp.status().is_success() {
        return Err(format!("Download returned HTTP {}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(0);
    let part = dest.with_extension("part");
    let mut file =
        std::fs::File::create(&part).map_err(|err| format!("Could not create temp file: {err}"))?;
    let mut buf = vec![0_u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_percent: u64 = u64::MAX;
    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|err| format!("Network read failed: {err}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|err| format!("Disk write failed: {err}"))?;
        downloaded += n as u64;
        if total > 0 {
            let pct = (downloaded * 100 / total).min(100);
            if pct != last_percent && (pct % 2 == 0 || pct == 100) {
                last_percent = pct;
                on_status(format!("{label} {pct}%"));
            }
        }
    }
    file.flush()
        .map_err(|err| format!("Disk flush failed: {err}"))?;
    drop(file);
    if dest.exists() {
        let _ = std::fs::remove_file(dest);
    }
    std::fs::rename(&part, dest).map_err(|err| format!("Could not save downloaded file: {err}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn ensure_whisper_cli(dir: &Path, on_status: &impl Fn(String)) -> Result<PathBuf, String> {
    let cli = dir.join("whisper-cli.exe");
    let all_present = cli.is_file() && REQUIRED_DLLS.iter().all(|dll| dir.join(dll).is_file());
    if all_present {
        return Ok(cli);
    }
    let _guard = download_lock().lock().unwrap_or_else(|e| e.into_inner());
    let all_present = cli.is_file() && REQUIRED_DLLS.iter().all(|dll| dir.join(dll).is_file());
    if all_present {
        return Ok(cli);
    }
    std::fs::create_dir_all(dir)
        .map_err(|err| format!("Could not create whisper folder: {err}"))?;
    let zip_path = dir.join("whisper-bin-x64.zip");
    on_status("Downloading free speech engine (4 MB)…".to_owned());
    stream_download(
        WHISPER_BIN_ZIP_URL,
        &zip_path,
        "Downloading speech engine…",
        on_status,
    )?;
    let zip_file = std::fs::File::open(&zip_path)
        .map_err(|err| format!("Could not open speech engine archive: {err}"))?;
    let mut archive = zip::ZipArchive::new(zip_file)
        .map_err(|err| format!("Invalid speech engine archive: {err}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|err| format!("Could not read archive entry: {err}"))?;
        let Ok(entry_name) = entry.name() else {
            continue;
        };
        let leaf = Path::new(entry_name.as_ref())
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        if leaf.eq_ignore_ascii_case("whisper-cli.exe")
            || REQUIRED_DLLS
                .iter()
                .any(|dll| leaf.eq_ignore_ascii_case(dll))
        {
            let target = dir.join(&leaf);
            let mut out = std::fs::File::create(&target)
                .map_err(|err| format!("Could not extract {leaf}: {err}"))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|err| format!("Could not write {leaf}: {err}"))?;
        }
    }
    let _ = std::fs::remove_file(&zip_path);
    if !cli.is_file() {
        return Err("whisper-cli.exe was not found in downloaded archive".to_owned());
    }
    Ok(cli)
}

#[cfg(not(target_os = "windows"))]
fn ensure_whisper_cli(_dir: &Path, _on_status: &impl Fn(String)) -> Result<PathBuf, String> {
    for candidate in ["whisper-cli", "whisper-cpp", "main"] {
        if let Ok(output) = std::process::Command::new("which").arg(candidate).output()
            && output.status.success()
        {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !path.is_empty() {
                return Ok(PathBuf::from(path));
            }
        }
    }
    Err("Install whisper-cli or set a free Groq API key in Settings.".to_owned())
}

fn ensure_model(
    dir: &Path,
    model: WhisperModel,
    on_status: &impl Fn(String),
) -> Result<PathBuf, String> {
    let path = dir.join(model_filename(model));
    let ready = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| m.len() > 1_000_000)
            .unwrap_or(false)
    };
    if ready(&path) {
        return Ok(path);
    }
    let _guard = download_lock().lock().unwrap_or_else(|e| e.into_inner());
    if ready(&path) {
        return Ok(path);
    }
    std::fs::create_dir_all(dir)
        .map_err(|err| format!("Could not create whisper folder: {err}"))?;
    let label = format!("Downloading {} model…", model_label(model));
    on_status(label.clone());
    stream_download(model_url(model), &path, &label, on_status)?;
    if !ready(&path) {
        return Err("Downloaded model file is incomplete".to_owned());
    }
    Ok(path)
}

fn transcribe_local(
    whisper_dir: &Path,
    model: WhisperModel,
    audio_path: &Path,
    on_status: &impl Fn(String),
) -> Result<String, String> {
    let cli = ensure_whisper_cli(whisper_dir, on_status)?;
    let model_path = ensure_model(whisper_dir, model, on_status)?;
    on_status("Transcribing…".to_owned());
    let wav_bytes = decode_to_wav_16k(audio_path)?;
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_wav =
        std::env::temp_dir().join(format!("zapfast-stt-{}-{seq}.wav", std::process::id()));
    std::fs::write(&temp_wav, &wav_bytes)
        .map_err(|err| format!("Could not write temporary WAV: {err}"))?;

    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 6))
        .unwrap_or(4)
        .to_string();
    let mut cmd = std::process::Command::new(&cli);
    cmd.current_dir(whisper_dir).args([
        "-m",
        model_path.to_string_lossy().as_ref(),
        "-f",
        temp_wav.to_string_lossy().as_ref(),
        "-l",
        "auto",
        "-nt",
        "--no-prints",
        "-t",
        &threads,
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output();
    let _ = std::fs::remove_file(&temp_wav);
    let output = output.map_err(|err| format!("Could not run whisper-cli: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let snippet = stderr.trim().lines().last().unwrap_or("unknown error");
        return Err(format!("Whisper failed: {snippet}"));
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let cleaned = clean_transcript(&raw);
    if cleaned.is_empty() {
        Err("No speech detected in this voice note.".to_owned())
    } else {
        Ok(cleaned)
    }
}

fn transcribe_groq(
    api_key: &str,
    audio_path: &Path,
    on_status: &impl Fn(String),
) -> Result<String, String> {
    on_status("Transcribing (Groq)…".to_owned());
    let audio_bytes =
        std::fs::read(audio_path).map_err(|err| format!("Could not read audio file: {err}"))?;
    let file_name = audio_path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("voice.ogg");
    let boundary = "----ZapFastWhisperBoundary7f9c2a1b";
    let mut body = Vec::with_capacity(audio_bytes.len() + 512);
    write!(
        &mut body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    )
    .ok();
    body.extend_from_slice(&audio_bytes);
    write!(
        &mut body,
        "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-large-v3-turbo\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\ntext\r\n--{boundary}--\r\n"
    )
    .ok();

    let client = build_http_client(Some(Duration::from_secs(60)))?;
    let resp = client
        .post("https://api.groq.com/openai/v1/audio/transcriptions")
        .header("Authorization", format!("Bearer {}", api_key.trim()))
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .map_err(|err| format!("Groq request failed: {err}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .map_err(|err| format!("Could not read Groq response: {err}"))?;
    if !status.is_success() {
        return Err(format!("Groq API error ({status})"));
    }
    let cleaned = clean_transcript(&text);
    if cleaned.is_empty() {
        Err("No speech detected in this voice note.".to_owned())
    } else {
        Ok(cleaned)
    }
}

fn clean_transcript(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.eq_ignore_ascii_case("[BLANK_AUDIO]")
                && !line.eq_ignore_ascii_case("(BLANK_AUDIO)")
        })
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned()
}

/// Transcribes `audio_path` using Groq (when `groq_api_key` is set) or 100%
/// free local offline `whisper.cpp` (auto-downloading engine + model once into
/// `whisper_dir`).
pub fn transcribe_file(
    whisper_dir: &Path,
    model: WhisperModel,
    groq_api_key: &str,
    audio_path: &Path,
    on_status: impl Fn(String),
) -> Result<String, String> {
    if !audio_path.is_file() {
        return Err("Audio file is not downloaded yet.".to_owned());
    }
    if !groq_api_key.trim().is_empty() {
        match transcribe_groq(groq_api_key, audio_path, &on_status) {
            Ok(text) => return Ok(text),
            Err(err) => {
                log::warn!("Groq transcription failed ({err}), falling back to local Whisper");
            }
        }
    }
    transcribe_local(whisper_dir, model, audio_path, &on_status)
}
