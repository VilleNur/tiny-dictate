//! Platform-neutral core for `tiny-dictate` (shared between Linux desktop and Android).
//!
//! Modules:
//! - `engine`: TinyASR v10 model store, `tinylid` dual/multi-language router, streaming + second-pass utterances
//! - `speaker`: WeSpeaker ResNet34-LM pure-Rust ONNX diarization, named voiceprints, speaker rename
//! - `pipeline`: extensible text post-processing chain
//! - `archive`: daily / per-entry Markdown autosave, crash-proof incremental live meeting writer, history persistence
//! - `ai`: customizable AI cleanup prompt builder and optional local/custom CLI cleanup runner
//! - `models`: 39-language TinyASR catalog and resumable/atomic model downloaders
//! - `config` & `protocol`: TOML settings and IPC data structures
//! - `wav`: RIFF WAV reader & RMS audio level meter

pub mod ai;
pub mod archive;
pub mod attachments;
pub mod config;
pub mod engine;
pub mod meeting;
pub mod models;
pub mod pipeline;
pub mod protocol;
pub mod speaker;
pub mod vision;
pub mod wav;

pub use tinyasr;
