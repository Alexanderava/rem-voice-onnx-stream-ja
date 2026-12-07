//! Resident sidecar for streaming TTS.
//!
//! Loads the model once, prints a `ready` frame, then serves synthesis requests
//! read from stdin and writes length-prefixed raw PCM frames to stdout.
//! All logging goes to stderr so stdout stays a clean binary stream.
//!
//! Request (one JSON object per line, UTF-8):
//!   {"id":1,"text":"レムは、二二くんが大好きです。","lang":"ja"}
//!
//! Frame layout on stdout (little-endian):
//!   magic "RMP1" | u8 kind | u32 req_id | u32 payload_len | payload
//!   kind 1 = ready  : payload = JSON {"sample_rate":32000,"channels":1,"bits":32}
//!   kind 2 = audio  : payload = f32le interleaved PCM
//!   kind 3 = done   : payload = JSON {"id":..,"chunks":..,"audio_ms":..}
//!   kind 4 = error  : payload = UTF-8 message
//!
//! Cancellation: sending a request with a new id cancels the one in flight.
//! The process never exits for cancellation; the model stays loaded.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

use clap::{Parser, ValueEnum};
use gpt_sovits_onnx_rs::*;
use hound::WavSpec;

#[derive(Parser, Debug)]
struct Args {
    #[arg(long, default_value = "gpt-sovits-upstream/onnx-patched/v2pro-quality")]
    model_path: PathBuf,
    #[arg(long)]
    params: Option<PathBuf>,
    /// Reference WAV used for every request. Loaded once at startup.
    #[arg(long, default_value = "ref.wav")]
    ref_audio: PathBuf,
    /// Accurate transcript of the reference WAV.
    #[arg(long)]
    ref_text: String,
    #[arg(long, default_value = "auto", value_enum)]
    ref_lang: CliLanguage,
    #[arg(long, default_value_t = 8)]
    block_tokens: usize,
    #[arg(long)]
    top_k: Option<usize>,
    #[arg(long)]
    top_p: Option<f32>,
    #[arg(long)]
    temperature: Option<f32>,
    #[arg(long)]
    repetition_penalty: Option<f32>,
    #[arg(long)]
    seed: Option<u64>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliLanguage {
    #[value(alias = "zh", alias = "en")]
    Auto,
    #[value(name = "ja")]
    Japanese,
    #[value(name = "yue")]
    Cantonese,
}

impl From<CliLanguage> for LangId {
    fn from(language: CliLanguage) -> Self {
        match language {
            CliLanguage::Auto => LangId::Auto,
            CliLanguage::Japanese => LangId::Japanese,
            CliLanguage::Cantonese => LangId::AutoYue,
        }
    }
}

const MAGIC: &[u8; 4] = b"RMP1";
const KIND_READY: u8 = 1;
const KIND_AUDIO: u8 = 2;
const KIND_DONE: u8 = 3;
const KIND_ERROR: u8 = 4;

fn write_frame(out: &mut impl Write, kind: u8, req_id: u32, payload: &[u8]) -> io::Result<()> {
    out.write_all(MAGIC)?;
    out.write_all(&[kind])?;
    out.write_all(&req_id.to_le_bytes())?;
    out.write_all(&(payload.len() as u32).to_le_bytes())?;
    out.write_all(payload)?;
    out.flush()
}

fn pcm_to_bytes(samples: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(samples.len() * 4);
    for value in samples {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

#[derive(serde::Deserialize)]
struct Request {
    id: u32,
    #[serde(default)]
    text: String,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    block_tokens: Option<usize>,
}

fn parse_lang(raw: Option<&str>, fallback: LangId) -> LangId {
    // LangId has only Auto / AutoYue / Japanese; zh and en both go through Auto.
    match raw.map(|value| value.trim().to_ascii_lowercase()).as_deref() {
        Some("ja") | Some("japanese") => LangId::Japanese,
        Some("yue") | Some("cantonese") => LangId::AutoYue,
        Some("auto") | Some("zh") | Some("en") | None => fallback,
        _ => fallback,
    }
}

fn main() -> Result<(), GSVError> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    // ---- model loads exactly once ----
    let args = Args::parse();
    if !args.ref_audio.is_file() {
        return Err(GSVError::FileNotFound(format!(
            "Reference WAV missing at {}",
            args.ref_audio.display()
        )));
    }
    let mut infer = match &args.params {
        Some(path) => InferParams::from_file(path)?,
        None => InferParams::from_bundle(&args.model_path)?,
    };
    if let Some(v) = args.top_k {
        infer.top_k = v;
    }
    if let Some(v) = args.top_p {
        infer.top_p = v;
    }
    if let Some(v) = args.temperature {
        infer.temperature = v;
    }
    if let Some(v) = args.repetition_penalty {
        infer.repetition_penalty = v;
    }
    if let Some(v) = args.seed {
        infer.seed = Some(v);
    }

    let mut model = TTSModel::from_bundle(&args.model_path)?;
    model.process_reference_sync(&args.ref_audio, &args.ref_text, args.ref_lang.into())?;

    let stdout = Arc::new(std::sync::Mutex::new(io::stdout()));
    {
        let mut out = stdout.lock().unwrap();
        let spec_json = b"{\"sample_rate\":32000,\"channels\":1,\"bits\":32}";
        write_frame(&mut *out, KIND_READY, 0, spec_json)
            .map_err(|e| GSVError::from(format!("write ready frame: {e}")))?;
    }
    eprintln!("ready model={} block_tokens={}", args.model_path.display(), args.block_tokens);

    // ---- request queue: reader thread -> synthesizer thread ----
    let (tx, rx) = mpsc::channel::<Request>();
    let current_id = Arc::new(AtomicU32::new(0));
    let cancel = Arc::new(AtomicBool::new(false));

    let reader_id = Arc::clone(&current_id);
    let reader_cancel = Arc::clone(&cancel);
    std::thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<Request>(trimmed) {
                Ok(req) => {
                    if req.text.trim().is_empty() {
                        continue;
                    }
                    // A new request supersedes whatever is in flight.
                    reader_cancel.store(true, Ordering::SeqCst);
                    reader_id.store(req.id, Ordering::SeqCst);
                    if tx.send(req).is_err() {
                        break;
                    }
                }
                Err(err) => eprintln!("bad request: {err}"),
            }
        }
    });

    let ref_lang: LangId = args.ref_lang.into();
    let _ = ref_lang;

    while let Ok(req) = rx.recv() {
        let my_id = req.id;
        let lang = parse_lang(req.lang.as_deref(), args.lang_fallback());
        let block_tokens = req.block_tokens.unwrap_or(args.block_tokens);
        cancel.store(false, Ordering::SeqCst);

        let started = Instant::now();
        let chunks = Arc::new(AtomicUsize::new(0));
        let audio_samples = Arc::new(AtomicUsize::new(0));
        let first_chunk_ms = Arc::new(AtomicU64::new(0)); // millis * 10

        let out_handle = Arc::clone(&stdout);
        let cancel_flag = Arc::clone(&cancel);
        let my_id_copy = my_id;
        let chunks_emit = Arc::clone(&chunks);
        let samples_emit = Arc::clone(&audio_samples);
        let first_emit = Arc::clone(&first_chunk_ms);
        let cancel_emit = Arc::clone(&cancel);

        let result = model.synthesize_token_chunks_sync(
            &req.text,
            infer.to_sampling_params(),
            lang,
            PostprocessParams::default(),
            TokenStreamOptions {
                block_tokens,
                vits_left_context_tokens: None,
            },
            || cancel_flag.load(Ordering::SeqCst),
            move |_spec: WavSpec, chunk: Vec<f32>| {
                // A newer request superseded this one: stop without emitting.
                if cancel_emit.load(Ordering::SeqCst) {
                    return false;
                }
                if chunk.is_empty() {
                    return true;
                }
                if chunks_emit.fetch_add(1, Ordering::SeqCst) == 0 {
                    let ms = started.elapsed().as_secs_f64() * 1000.0;
                    first_emit.store((ms * 10.0) as u64, Ordering::SeqCst);
                }
                samples_emit.fetch_add(chunk.len(), Ordering::SeqCst);
                let payload = pcm_to_bytes(&chunk);
                let mut guard = out_handle.lock().unwrap();
                if write_frame(&mut *guard, KIND_AUDIO, my_id_copy, &payload).is_err() {
                    return false;
                }
                true
            },
        );

        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let chunk_count = chunks.load(Ordering::SeqCst);
        let sample_count = audio_samples.load(Ordering::SeqCst);
        let first_ms = first_chunk_ms.load(Ordering::SeqCst) as f64 / 10.0;
        let audio_ms = 1000.0 * sample_count as f64 / 32_000.0;

        let was_cancelled = cancel.load(Ordering::SeqCst);
        match result {
            Ok(()) if was_cancelled => {
                eprintln!("cancelled id={my_id} after chunks={chunk_count}");
            }
            Ok(()) => {
                let done = format!(
                    "{{\"id\":{my_id},\"chunks\":{chunk_count},\"first_ms\":{first_ms:.1},\"audio_ms\":{audio_ms:.1},\"rtf\":{:.3}}}",
                    if audio_ms > 0.0 { elapsed_ms / audio_ms } else { 0.0 }
                );
                let mut guard = stdout.lock().unwrap();
                let _ = write_frame(&mut *guard, KIND_DONE, my_id, done.as_bytes());
                eprintln!(
                    "done id={my_id} chunks={chunk_count} first_ms={first_ms:.1} audio_ms={audio_ms:.1}"
                );
            }
            Err(err) => {
                let msg = err.to_string();
                let mut guard = stdout.lock().unwrap();
                let _ = write_frame(&mut *guard, KIND_ERROR, my_id, msg.as_bytes());
                eprintln!("error id={my_id}: {msg}");
                if cancel.load(Ordering::SeqCst) {
                    eprintln!("id={my_id} cancelled");
                }
            }
        }
    }

    Ok(())
}

impl Args {
    fn lang_fallback(&self) -> LangId {
        LangId::Auto
    }
}
