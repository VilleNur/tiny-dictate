use crate::audio::AudioBackend;
use crate::audio::pipewire::PipeWireBackend;
use crate::output::OutputDispatcher;
use crate::output::clipboard;
use crate::shortcuts::PortalShortcuts;
use crate::ws::{self, WsFrame};
use std::collections::{HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::{FromRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tiny_dictate_core::archive;
use tiny_dictate_core::config::Config;
use tiny_dictate_core::engine::ModelStore;
use tiny_dictate_core::engine::router::LanguageRouter;
use tiny_dictate_core::pipeline::Pipeline;
use tiny_dictate_core::protocol::{Command, DaemonEvent, DictationState, HistoryEntry, Response};
use tiny_dictate_core::speaker::{self, SPEAKER_MODEL_FILE, SpeakerModel, VoiceProfile};

mod handlers;
mod session;

use handlers::*;
use session::*;

const SUBSCRIBER_QUEUE_CAP: usize = 64;
const SUBSCRIBER_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) enum DaemonMsg {
    Rpc {
        cmd: Command,
        reply: mpsc::Sender<Response>,
    },
    PackDownloaded {
        code: String,
        pack: String,
        result: Result<(), String>,
    },
    SpeakerModelDownloaded {
        result: Result<(), String>,
    },
    AttachmentReady {
        target_entry_id: Option<u64>,
        timestamp_secs: f32,
        original_filename: Option<String>,
        title: Option<String>,
        comment: Option<String>,
        prepared_bytes: Vec<u8>,
        thumbnail_bytes: Option<Vec<u8>>,
        already_sanitized: bool,
    },
    AttachmentCaptureError {
        message: String,
    },
    AttachmentAnalyzed {
        target_entry_id: Option<u64>,
        attachment_id: String,
        result: Result<tiny_dictate_core::attachments::VisualAnalysis, String>,
    },
    AiSummaryFingerprintUpdated {
        entry_id: u64,
        fingerprint: String,
    },
}

/// Shared mutable daemon state passed cleanly to RPC handlers without long argument lists.
pub(super) struct DaemonCtx<'a> {
    pub cfg: &'a mut Config,
    pub config_path: Option<&'a Path>,
    pub router: &'a mut LanguageRouter,
    pub pipeline: &'a mut Pipeline,
    pub output: &'a mut OutputDispatcher,
    pub speaker_model: &'a mut Option<SpeakerModel>,
    pub voices: &'a mut Vec<VoiceProfile>,
    pub voices_save_blocked: bool,
    pub startup_warning: Option<String>,
    pub portal: &'a mut Option<PortalShortcuts>,
    pub history: &'a mut VecDeque<HistoryEntry>,
    pub hub: &'a SubscriberHub,
    pub msg_tx: &'a mpsc::Sender<DaemonMsg>,
    pub in_flight_downloads: &'a mut HashSet<String>,
    pub speaker_dl_in_flight: &'a mut bool,
    pub ai_cancel_slot: &'a Arc<Mutex<Option<Arc<AtomicBool>>>>,
}

enum WsOutMsg {
    Text(String),
    Pong(Vec<u8>),
    Close,
}

#[derive(Clone)]
enum SubscriberSender {
    Unix {
        tx: mpsc::SyncSender<String>,
        close_stream: Arc<UnixStream>,
    },
    WebSocket {
        tx: mpsc::SyncSender<WsOutMsg>,
        close_stream: Arc<TcpStream>,
    },
}

impl SubscriberSender {
    fn try_send_event(&self, json: &str, droppable: bool) -> bool {
        match self {
            Self::Unix { tx, close_stream } => match tx.try_send(json.to_string()) {
                Ok(()) => true,
                Err(mpsc::TrySendError::Full(_)) => {
                    if droppable {
                        true
                    } else {
                        let _ = close_stream.shutdown(Shutdown::Both);
                        false
                    }
                }
                Err(mpsc::TrySendError::Disconnected(_)) => false,
            },
            Self::WebSocket { tx, close_stream } => {
                match tx.try_send(WsOutMsg::Text(json.to_string())) {
                    Ok(()) => true,
                    Err(mpsc::TrySendError::Full(_)) => {
                        if droppable {
                            true
                        } else {
                            // Shut down the TCP stream so handle_ws_client exits and the widget reconnects!
                            let _ = close_stream.shutdown(Shutdown::Both);
                            false
                        }
                    }
                    Err(mpsc::TrySendError::Disconnected(_)) => false,
                }
            }
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct SubscriberHub {
    clients: Arc<Mutex<Vec<SubscriberSender>>>,
}

impl SubscriberHub {
    /// Registers a Unix-socket subscriber backed by a bounded queue + dedicated writer thread
    /// with a write timeout so a stalled reader can never block the daemon.
    fn add_unix(&self, stream: UnixStream) {
        let _ = stream.set_write_timeout(Some(SUBSCRIBER_WRITE_TIMEOUT));
        let Ok(close_clone) = stream.try_clone() else {
            return;
        };
        let (tx, rx) = mpsc::sync_channel::<String>(SUBSCRIBER_QUEUE_CAP);
        thread::Builder::new()
            .name("ipc-unix-writer".into())
            .spawn(move || {
                let mut stream = stream;
                while let Ok(json) = rx.recv() {
                    let mut line = json;
                    line.push('\n');
                    if stream.write_all(line.as_bytes()).is_err() || stream.flush().is_err() {
                        break;
                    }
                }
                let _ = stream.shutdown(Shutdown::Both);
            })
            .ok();

        if let Ok(mut guard) = self.clients.lock() {
            guard.push(SubscriberSender::Unix {
                tx,
                close_stream: Arc::new(close_clone),
            });
        }
    }

    fn add_ws_sender(&self, tx: mpsc::SyncSender<WsOutMsg>, close_stream: Arc<TcpStream>) {
        if let Ok(mut guard) = self.clients.lock() {
            guard.push(SubscriberSender::WebSocket { tx, close_stream });
        }
    }

    pub(super) fn broadcast(&self, event: &DaemonEvent) {
        let Ok(json) = serde_json::to_string(event) else {
            return;
        };
        let droppable = matches!(
            event,
            DaemonEvent::AudioLevel { .. } | DaemonEvent::Partial { .. }
        );

        if let Ok(mut guard) = self.clients.lock() {
            guard.retain(|sub| sub.try_send_event(&json, droppable));
        }
    }
}

/// Returns the `0600` runtime token file path sibling to `socket_path`.
pub fn ws_token_path(socket_path: &Path) -> PathBuf {
    socket_path
        .parent()
        .unwrap_or_else(|| Path::new("/tmp"))
        .join("tiny-dictate.ws-token")
}

fn generate_ws_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    let mut f = fs::File::open("/dev/urandom")
        .map_err(|e| format!("failed to open /dev/urandom for WS token: {e}"))?;
    f.read_exact(&mut bytes)
        .map_err(|e| format!("failed to read /dev/urandom for WS token: {e}"))?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

fn write_ws_token_file(path: &Path, token: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create runtime dir {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("failed to create WS token file {}: {e}", tmp.display()))?;
    f.write_all(token.as_bytes())
        .and_then(|()| f.write_all(b"\n"))
        .and_then(|()| f.flush())
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("failed to write WS token file: {e}")
        })?;
    drop(f);
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("failed to chmod WS token file: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("failed to move WS token file {}: {e}", path.display())
    })
}

fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

static SIGNAL_PIPE_WR: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_term_signal(_sig: i32) {
    unsafe extern "C" {
        fn write(fd: i32, buf: *const std::ffi::c_void, count: usize) -> isize;
    }
    let fd = SIGNAL_PIPE_WR.load(Ordering::Relaxed);
    if fd >= 0 {
        let b = 1u8;
        unsafe {
            let _ = write(fd, (&b as *const u8).cast(), 1);
        }
    }
}

/// Installs zero-CPU `SIGTERM`/`SIGINT` handlers using a Unix self-pipe that dispatches
/// `Command::Shutdown` through the main event loop so active meetings finalize cleanly and
/// runtime socket/token files are always removed.
fn install_signal_shutdown(msg_tx: mpsc::Sender<DaemonMsg>) {
    unsafe extern "C" {
        fn pipe(fds: *mut i32) -> i32;
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    let mut fds = [-1i32; 2];
    if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
        return;
    }
    let rd_fd: RawFd = fds[0];
    let wr_fd: RawFd = fds[1];
    SIGNAL_PIPE_WR.store(wr_fd, Ordering::SeqCst);
    unsafe {
        signal(SIGINT, handle_term_signal);
        signal(SIGTERM, handle_term_signal);
    }
    let _ = thread::Builder::new()
        .name("signal-shutdown".into())
        .spawn(move || {
            let mut f = unsafe { fs::File::from_raw_fd(rd_fd) };
            let mut buf = [0u8; 1];
            if f.read_exact(&mut buf).is_ok() {
                let (rtx, rrx) = mpsc::channel();
                if msg_tx
                    .send(DaemonMsg::Rpc {
                        cmd: Command::Shutdown,
                        reply: rtx,
                    })
                    .is_ok()
                {
                    let _ = rrx.recv_timeout(Duration::from_secs(10));
                }
            }
        });
}

pub fn run(mut cfg: Config, config_path: Option<PathBuf>) -> Result<(), String> {
    let socket_path = cfg.socket_path();
    prepare_socket(&socket_path)?;
    let token_path = ws_token_path(&socket_path);
    if cfg.archive.enabled {
        let _ = fs::create_dir_all(cfg.archive_dir());
    }

    let mut store = ModelStore::load(&cfg)?;
    let mut router = LanguageRouter::new(&cfg.languages, store.loaded_languages());
    let audio_backend = PipeWireBackend::new(&cfg.audio);
    let mut pipeline = Pipeline::from_config(&cfg.pipeline);
    let mut output = OutputDispatcher::from_config(&cfg.output)?;
    let voice_load = speaker::load_voices_checked(&cfg.voices_path());
    let mut voices = voice_load.voices;
    let voices_save_blocked = voice_load.save_blocked;
    let startup_voice_err = voice_load.error;
    if let Some(ref e) = startup_voice_err {
        eprintln!("[daemon] warning: {e}");
    }

    let mut speaker_model: Option<SpeakerModel> = if cfg.diarization.enabled {
        let p = cfg.models_dir().join(SPEAKER_MODEL_FILE);
        if p.exists() {
            match SpeakerModel::load(&p) {
                Ok(m) => Some(m),
                Err(e) => {
                    eprintln!("[daemon] warning: failed loading speaker model: {e}");
                    None
                }
            }
        } else {
            eprintln!(
                "[daemon] warning: diarization enabled but {} not downloaded yet",
                p.display()
            );
            None
        }
    } else {
        None
    };

    let listener = UnixListener::bind(&socket_path)
        .map_err(|e| format!("failed to bind socket {}: {e}", socket_path.display()))?;
    let _ = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600));

    let (msg_tx, msg_rx) = mpsc::channel::<DaemonMsg>();
    let hub = SubscriberHub::default();
    install_signal_shutdown(msg_tx.clone());

    let accept_hub = hub.clone();
    let accept_tx = msg_tx.clone();
    thread::Builder::new()
        .name("ipc-unix-accept".into())
        .spawn(move || accept_unix_loop(listener, accept_tx, accept_hub))
        .map_err(|e| format!("failed to spawn Unix IPC thread: {e}"))?;

    let mut wrote_token = false;
    let ws_label = if cfg.general.ws_port > 0 {
        let ws_port = cfg.general.ws_port;
        let addr = format!("127.0.0.1:{ws_port}");
        match TcpListener::bind(&addr) {
            Ok(tcp) => {
                let token = generate_ws_token()?;
                write_ws_token_file(&token_path, &token)?;
                wrote_token = true;
                let ws_token = Arc::new(token);
                let ws_hub = hub.clone();
                let ws_tx = msg_tx.clone();
                thread::Builder::new()
                    .name("ipc-ws-accept".into())
                    .spawn(move || accept_ws_loop(tcp, ws_port, ws_token, ws_tx, ws_hub))
                    .map_err(|e| format!("failed to spawn WebSocket thread: {e}"))?;
                format!("ws://{addr} (auth token: {})", token_path.display())
            }
            Err(e) => {
                eprintln!("[daemon] warning: failed to bind WebSocket on {addr}: {e}");
                "disabled".to_string()
            }
        }
    } else {
        "disabled".to_string()
    };

    let mut portal: Option<PortalShortcuts> = if cfg.shortcuts.portal_enabled {
        Some(spawn_portal(&cfg, &msg_tx))
    } else {
        None
    };

    eprintln!(
        "[daemon] ready on {} (ws: {}) | mode={} | active={:?} | source={} | voices={} | output={}",
        socket_path.display(),
        ws_label,
        router.mode(),
        router.active_languages(),
        cfg.audio.source,
        voices.len(),
        output.mode_label()
    );

    if let Some(ref err) = startup_voice_err {
        hub.broadcast(&DaemonEvent::Error {
            message: err.clone(),
        });
    }

    let result = event_loop(
        &mut cfg,
        config_path.as_deref(),
        &mut store,
        &mut router,
        &audio_backend,
        &mut pipeline,
        &mut output,
        &mut speaker_model,
        &mut voices,
        voices_save_blocked,
        startup_voice_err,
        &mut portal,
        &hub,
        &msg_tx,
        &msg_rx,
    );

    if let Some(p) = portal.take() {
        p.stop();
    }
    let _ = fs::remove_file(&socket_path);
    if wrote_token {
        let _ = fs::remove_file(&token_path);
    }
    result
}

pub(super) fn spawn_portal(cfg: &Config, msg_tx: &mpsc::Sender<DaemonMsg>) -> PortalShortcuts {
    let tx = msg_tx.clone();
    PortalShortcuts::start(cfg.shortcuts.clone(), move |cmd| {
        let (rtx, _rrx) = mpsc::channel();
        let _ = tx.send(DaemonMsg::Rpc { cmd, reply: rtx });
    })
}

#[allow(clippy::too_many_arguments)]
fn event_loop(
    cfg: &mut Config,
    config_path: Option<&Path>,
    store: &mut ModelStore,
    router: &mut LanguageRouter,
    audio_backend: &dyn AudioBackend,
    pipeline: &mut Pipeline,
    output: &mut OutputDispatcher,
    speaker_model: &mut Option<SpeakerModel>,
    voices: &mut Vec<VoiceProfile>,
    voices_save_blocked: bool,
    startup_warning: Option<String>,
    portal: &mut Option<PortalShortcuts>,
    hub: &SubscriberHub,
    msg_tx: &mpsc::Sender<DaemonMsg>,
    msg_rx: &mpsc::Receiver<DaemonMsg>,
) -> Result<(), String> {
    let (mut history, mut next_history_id) = if cfg.archive.persist_history {
        archive::load_history(&cfg.history_path(), cfg.general.history_limit)
    } else {
        (VecDeque::with_capacity(cfg.general.history_limit), 1)
    };

    // Recover any crash-orphaned *_meeting.md files into history on startup.
    let recovered = archive::recover_orphan_meetings(
        &cfg.archive_dir(),
        &mut history,
        &mut next_history_id,
        cfg.general.history_limit,
    );
    if recovered > 0 {
        eprintln!("[daemon] recovered {recovered} orphan meeting file(s) into history");
        if cfg.archive.persist_history {
            let _ = archive::save_history(&cfg.history_path(), &history);
        }
    }

    let mut in_flight_downloads: HashSet<String> = HashSet::new();
    let mut deferred_downloads: Vec<(String, String, Result<(), String>)> = Vec::new();
    let mut speaker_dl_in_flight = false;
    let mut deferred_speaker_dl: Option<Result<(), String>> = None;
    let ai_cancel_slot: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));

    loop {
        if !deferred_downloads.is_empty() {
            for (code, pack, res) in deferred_downloads.drain(..) {
                in_flight_downloads.remove(&pack);
                let mut ctx = DaemonCtx {
                    cfg,
                    config_path,
                    router,
                    pipeline,
                    output,
                    speaker_model,
                    voices,
                    voices_save_blocked,
                    startup_warning: startup_warning.clone(),
                    portal,
                    history: &mut history,
                    hub,
                    msg_tx,
                    in_flight_downloads: &mut in_flight_downloads,
                    speaker_dl_in_flight: &mut speaker_dl_in_flight,
                    ai_cancel_slot: &ai_cancel_slot,
                };
                finish_language_download(&mut ctx, store, &code, &pack, res);
            }
        }
        if let Some(res) = deferred_speaker_dl.take() {
            speaker_dl_in_flight = false;
            finish_speaker_download(cfg, speaker_model, voices, portal.as_ref(), hub, res);
        }

        // Idle: sleep on channel with 0% CPU usage.
        let Ok(msg) = msg_rx.recv() else {
            break;
        };

        let mut ctx = DaemonCtx {
            cfg,
            config_path,
            router,
            pipeline,
            output,
            speaker_model,
            voices,
            voices_save_blocked,
            startup_warning: startup_warning.clone(),
            portal,
            history: &mut history,
            hub,
            msg_tx,
            in_flight_downloads: &mut in_flight_downloads,
            speaker_dl_in_flight: &mut speaker_dl_in_flight,
            ai_cancel_slot: &ai_cancel_slot,
        };

        match msg {
            DaemonMsg::PackDownloaded { code, pack, result } => {
                ctx.in_flight_downloads.remove(&pack);
                finish_language_download(&mut ctx, store, &code, &pack, result);
            }
            DaemonMsg::SpeakerModelDownloaded { result } => {
                *ctx.speaker_dl_in_flight = false;
                finish_speaker_download(
                    ctx.cfg,
                    ctx.speaker_model,
                    ctx.voices,
                    ctx.portal.as_ref(),
                    ctx.hub,
                    result,
                );
            }
            DaemonMsg::AttachmentReady {
                target_entry_id,
                timestamp_secs,
                original_filename,
                title,
                comment,
                prepared_bytes,
                thumbnail_bytes,
                already_sanitized,
            } => {
                if let Some(id) = target_entry_id {
                    if let Err(err) = apply_attachment_to_history(
                        &mut ctx,
                        id,
                        timestamp_secs,
                        original_filename.as_deref(),
                        title.as_deref(),
                        comment.as_deref(),
                        &prepared_bytes,
                        thumbnail_bytes.as_deref(),
                        already_sanitized,
                    ) {
                        ctx.hub.broadcast(&DaemonEvent::Error { message: err });
                    }
                } else {
                    // Late screenshot arrived right after meeting stopped — attach to most recent meeting if any.
                    if let Some(first_id) = ctx.history.front().map(|h| h.id) {
                        if let Err(err) = apply_attachment_to_history(
                            &mut ctx,
                            first_id,
                            timestamp_secs,
                            original_filename.as_deref(),
                            title.as_deref(),
                            comment.as_deref(),
                            &prepared_bytes,
                            thumbnail_bytes.as_deref(),
                            already_sanitized,
                        ) {
                            ctx.hub.broadcast(&DaemonEvent::Error { message: err });
                        }
                    } else {
                        ctx.hub.broadcast(&DaemonEvent::Error {
                            message: "Meeting ended before attachment arrived and no saved entry exists.".to_string(),
                        });
                    }
                }
            }
            DaemonMsg::AttachmentCaptureError { message } => {
                ctx.hub.broadcast(&DaemonEvent::Error { message });
            }
            DaemonMsg::AttachmentAnalyzed {
                target_entry_id,
                attachment_id,
                result,
            } => {
                if let Some(id) = target_entry_id {
                    apply_attachment_analysis_to_history(&mut ctx, id, &attachment_id, result);
                } else if let Some(id) = ctx
                    .history
                    .iter()
                    .find(|h| h.attachments.iter().any(|a| a.id == attachment_id))
                    .map(|h| h.id)
                {
                    apply_attachment_analysis_to_history(&mut ctx, id, &attachment_id, result);
                }
            }
            DaemonMsg::AiSummaryFingerprintUpdated {
                entry_id,
                fingerprint,
            } => {
                if let Some(entry) = ctx.history.iter_mut().find(|h| h.id == entry_id) {
                    entry.last_ai_attachments_fingerprint = if fingerprint.is_empty() {
                        None
                    } else {
                        Some(fingerprint)
                    };
                    if ctx.cfg.archive.persist_history {
                        let _ = archive::save_history(&ctx.cfg.history_path(), ctx.history);
                    }
                    ctx.hub.broadcast(&DaemonEvent::HistoryUpdated {
                        history: ctx.history.iter().map(HistoryEntry::sanitized_for_wire).collect(),
                    });
                }
            }
            DaemonMsg::Rpc { cmd, reply } => match cmd {
                Command::Auth { .. } => {
                    let _ = reply.send(Response::Ok {
                        message: Some("authenticated".to_string()),
                        state: None,
                    });
                }
                Command::Start { lang, auto_stop } | Command::Toggle { lang, auto_stop } => {
                    match run_listening_session(
                        &mut ctx,
                        store,
                        audio_backend,
                        msg_rx,
                        &mut next_history_id,
                        &mut deferred_downloads,
                        &mut deferred_speaker_dl,
                        lang.as_deref(),
                        auto_stop,
                        reply,
                    ) {
                        SessionOutcome::Continue => {}
                        SessionOutcome::Shutdown => break,
                    }
                }
                Command::EnrollVoice { name } => {
                    let resp = handle_enroll_voice(
                        &mut ctx,
                        store,
                        audio_backend,
                        msg_rx,
                        &mut deferred_downloads,
                        &mut deferred_speaker_dl,
                        &name,
                    );
                    let _ = reply.send(resp);
                }
                Command::DeleteVoice { name } => {
                    let _ = reply.send(handle_delete_voice(&mut ctx, store, &name));
                }
                Command::Bookmark { .. } => {
                    let _ = reply.send(Response::Error {
                        error: "cannot add bookmark while idle — start recording first".to_string(),
                    });
                }
                Command::RenameSpeaker {
                    id,
                    from,
                    to,
                    learn_voice,
                } => {
                    let _ = reply.send(handle_rename_speaker(
                        &mut ctx,
                        store,
                        id,
                        &from,
                        &to,
                        learn_voice,
                        DictationState::Idle,
                    ));
                }
                Command::CopyAiPrompt { id } => {
                    let _ = reply.send(handle_copy_ai_prompt(ctx.cfg, id, ctx.history));
                }
                Command::CleanWithAi { id } => {
                    let _ = reply.send(handle_clean_with_ai(
                        ctx.cfg,
                        id,
                        ctx.history,
                        ctx.hub,
                        ctx.msg_tx,
                        ctx.ai_cancel_slot,
                    ));
                }
                Command::CancelAiCleanup => {
                    let _ = reply.send(handle_cancel_ai_cleanup(ctx.ai_cancel_slot));
                }
                Command::SaveAiResult {
                    id,
                    label,
                    text,
                    copy,
                } => {
                    let _ = reply.send(handle_save_ai_result(
                        ctx.cfg,
                        id,
                        &label,
                        &text,
                        copy,
                        ctx.history,
                        ctx.hub,
                    ));
                }
                Command::CaptureScreenshot {
                    entry_id,
                    title,
                    comment,
                } => {
                    let resp = if let Some(id) = entry_id {
                        if let Some(entry) = ctx.history.iter().find(|h| h.id == id) {
                            let ts = entry.duration_secs.max(0.0);
                            spawn_capture_screenshot(Some(id), ts, title, comment, ctx.msg_tx);
                            Response::Ok {
                                message: Some("Select a region in Spectacle…".to_string()),
                                state: None,
                            }
                        } else {
                            Response::Error {
                                error: format!("history entry {id} not found"),
                            }
                        }
                    } else {
                        Response::Error {
                            error: "Start a meeting first, or attach a screenshot from a saved meeting card.".to_string(),
                        }
                    };
                    let _ = reply.send(resp);
                }
                Command::AttachImages {
                    entry_id,
                    paths,
                    title,
                    comment,
                    timestamp_secs,
                } => {
                    let resp = if let Some(id) = entry_id {
                        if let Some(entry) = ctx.history.iter().find(|h| h.id == id) {
                            let ts = timestamp_secs.unwrap_or(entry.duration_secs.max(0.0));
                            spawn_attach_images(Some(id), paths, ts, title, comment, ctx.msg_tx);
                            Response::Ok {
                                message: Some("Attaching image(s)…".to_string()),
                                state: None,
                            }
                        } else {
                            Response::Error {
                                error: format!("history entry {id} not found"),
                            }
                        }
                    } else {
                        Response::Error {
                            error: "Start a meeting first, or attach images from a saved meeting card.".to_string(),
                        }
                    };
                    let _ = reply.send(resp);
                }
                Command::PasteClipboardImage {
                    entry_id,
                    title,
                    comment,
                    timestamp_secs,
                } => {
                    let resp = if let Some(id) = entry_id {
                        if let Some(entry) = ctx.history.iter().find(|h| h.id == id) {
                            let ts = timestamp_secs.unwrap_or(entry.duration_secs.max(0.0));
                            spawn_paste_clipboard_image(Some(id), ts, title, comment, ctx.msg_tx);
                            Response::Ok {
                                message: Some("Reading clipboard image…".to_string()),
                                state: None,
                            }
                        } else {
                            Response::Error {
                                error: format!("history entry {id} not found"),
                            }
                        }
                    } else {
                        Response::Error {
                            error: "Start a meeting first, or paste an image onto a saved meeting card.".to_string(),
                        }
                    };
                    let _ = reply.send(resp);
                }
                Command::UpdateAttachment {
                    entry_id,
                    attachment_id,
                    patch,
                } => {
                    let resp = if let Some(id) = entry_id {
                        handle_update_history_attachment(&mut ctx, id, &attachment_id, patch)
                    } else {
                        Response::Error {
                            error: "No active meeting; specify entry_id to edit saved attachments.".to_string(),
                        }
                    };
                    let _ = reply.send(resp);
                }
                Command::RemoveAttachment {
                    entry_id,
                    attachment_id,
                } => {
                    let resp = if let Some(id) = entry_id {
                        handle_remove_history_attachment(&mut ctx, id, &attachment_id)
                    } else {
                        Response::Error {
                            error: "No active meeting; specify entry_id to remove saved attachments.".to_string(),
                        }
                    };
                    let _ = reply.send(resp);
                }
                Command::AnalyzeAttachment {
                    entry_id,
                    attachment_id,
                    force,
                } => {
                    let resp = if let Some(id) = entry_id {
                        handle_analyze_history_attachment(&mut ctx, id, &attachment_id, force)
                    } else {
                        Response::Error {
                            error: "No active meeting; specify entry_id to analyze saved attachments.".to_string(),
                        }
                    };
                    let _ = reply.send(resp);
                }
                Command::ImportMeetingBundle { bundle_path } => {
                    let _ = reply.send(handle_import_meeting_bundle(
                        &mut ctx,
                        store,
                        &mut next_history_id,
                        &bundle_path,
                    ));
                }
                Command::Stop | Command::Cancel => {
                    let _ = reply.send(Response::Ok {
                        message: Some("already idle".to_string()),
                        state: Some(Box::new(build_status_ctx(DictationState::Idle, &ctx, store))),
                    });
                }
                Command::Status => {
                    let _ = reply.send(Response::Ok {
                        message: None,
                        state: Some(Box::new(build_status_ctx(DictationState::Idle, &ctx, store))),
                    });
                }
                Command::SetLang { mode } => {
                    let _ = reply.send(handle_set_lang(&mut ctx, store, &mode, DictationState::Idle));
                }
                Command::CycleLang => {
                    let _ = reply.send(handle_cycle_lang(&mut ctx, store, DictationState::Idle));
                }
                Command::AddLanguage { code } => {
                    let _ = reply.send(handle_add_language(&mut ctx, store, &code));
                }
                Command::RemoveLanguage { code } => {
                    let _ = reply.send(handle_remove_language(&mut ctx, store, &code));
                }
                Command::Copy { text } => {
                    let resp = match clipboard::write_text(&text, false) {
                        Ok(()) => Response::Ok {
                            message: Some("copied".to_string()),
                            state: None,
                        },
                        Err(error) => Response::Error { error },
                    };
                    let _ = reply.send(resp);
                }
                Command::SetOutput { mode } => {
                    let _ = reply.send(handle_set_output(&mut ctx, store, &mode, DictationState::Idle));
                }
                Command::UpdateSettings { patch } => {
                    let _ = reply.send(handle_update_settings(&mut ctx, store, patch));
                }
                Command::SetVocabulary { phrases } => {
                    let _ = reply.send(handle_set_vocabulary(&mut ctx, store, phrases));
                }
                Command::DeleteHistory { id, delete_cleaned } => {
                    let _ = reply.send(handle_delete_history(
                        &mut ctx,
                        store,
                        id,
                        delete_cleaned,
                        DictationState::Idle,
                    ));
                }
                Command::ToggleStar { id } => {
                    let _ = reply.send(handle_toggle_star(&mut ctx, store, id, DictationState::Idle));
                }
                Command::ClearHistory => {
                    let _ = reply.send(handle_clear_history(&mut ctx, store, DictationState::Idle));
                }
                Command::Shutdown => {
                    let _ = reply.send(Response::Ok {
                        message: Some("shutting down".to_string()),
                        state: None,
                    });
                    break;
                }
                Command::Subscribe => {
                    let _ = reply.send(Response::Error {
                        error: "subscribe handled by accept loop".to_string(),
                    });
                }
            },
        }
    }

    Ok(())
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn accept_unix_loop(
    listener: UnixListener,
    msg_tx: mpsc::Sender<DaemonMsg>,
    hub: SubscriberHub,
) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let tx = msg_tx.clone();
        let hub = hub.clone();
        thread::spawn(move || handle_unix_client(stream, tx, hub));
    }
}

fn handle_unix_client(
    mut stream: UnixStream,
    msg_tx: mpsc::Sender<DaemonMsg>,
    hub: SubscriberHub,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(SUBSCRIBER_WRITE_TIMEOUT));
    let Ok(read_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
        return;
    }

    let cmd: Command = match serde_json::from_str(line.trim()) {
        Ok(c) => c,
        Err(e) => {
            let _ = write_json_line(
                &mut stream,
                &Response::Error {
                    error: format!("invalid command JSON: {e}"),
                },
            );
            return;
        }
    };

    if matches!(cmd, Command::Subscribe) {
        let (reply_tx, reply_rx) = mpsc::channel();
        if msg_tx
            .send(DaemonMsg::Rpc {
                cmd: Command::Status,
                reply: reply_tx,
            })
            .is_ok()
            && let Ok(resp) = reply_rx.recv()
            && write_json_line(&mut stream, &resp).is_ok()
        {
            hub.add_unix(stream);
        }
        return;
    }

    let (reply_tx, reply_rx) = mpsc::channel();
    if msg_tx
        .send(DaemonMsg::Rpc {
            cmd,
            reply: reply_tx,
        })
        .is_err()
    {
        let _ = write_json_line(
            &mut stream,
            &Response::Error {
                error: "daemon shutting down".to_string(),
            },
        );
        return;
    }

    if let Ok(resp) = reply_rx.recv() {
        let _ = write_json_line(&mut stream, &resp);
    }
}

fn accept_ws_loop(
    listener: TcpListener,
    ws_port: u16,
    expected_token: Arc<String>,
    msg_tx: mpsc::Sender<DaemonMsg>,
    hub: SubscriberHub,
) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let tx = msg_tx.clone();
        let hub = hub.clone();
        let tok = Arc::clone(&expected_token);
        thread::spawn(move || handle_ws_client(stream, ws_port, &tok, tx, hub));
    }
}

fn handle_ws_client(
    mut stream: TcpStream,
    ws_port: u16,
    expected_token: &str,
    msg_tx: mpsc::Sender<DaemonMsg>,
    hub: SubscriberHub,
) {
    let _ = stream.set_nodelay(true);
    if ws::handshake(&mut stream, ws_port).is_err() {
        return;
    }

    let Ok(mut read_stream) = stream.try_clone() else {
        return;
    };

    // Require explicit token authentication BEFORE sending Status, subscribing, or accepting commands.
    let _ = read_stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(SUBSCRIBER_WRITE_TIMEOUT));

    let authed = loop {
        match ws::read_frame(&mut read_stream) {
            Ok(WsFrame::Ping(payload)) => {
                if ws::write_pong_frame(&mut stream, &payload).is_err() {
                    break false;
                }
            }
            Ok(WsFrame::Pong) => continue,
            Ok(WsFrame::Close) | Err(_) => break false,
            Ok(WsFrame::Text(text)) => {
                let trimmed = text.trim();
                match serde_json::from_str::<Command>(trimmed) {
                    Ok(Command::Auth { token }) if ct_eq(token.trim(), expected_token) => {
                        break true;
                    }
                    _ => {
                        if let Ok(json) = serde_json::to_string(&Response::Error {
                            error: "authentication required".to_string(),
                        }) {
                            let _ = ws::write_text_frame(&mut stream, &json);
                        }
                        let _ = ws::write_close_frame(&mut stream);
                        break false;
                    }
                }
            }
        }
    };

    if !authed {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }

    let _ = read_stream.set_read_timeout(None);

    let Ok(close_stream) = stream.try_clone() else {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    };
    let close_stream = Arc::new(close_stream);

    // Spawn a bounded writer thread with write timeout so this WS client can never block the daemon.
    let (ws_tx, ws_rx) = mpsc::sync_channel::<WsOutMsg>(SUBSCRIBER_QUEUE_CAP);
    thread::Builder::new()
        .name("ipc-ws-writer".into())
        .spawn(move || {
            let mut stream = stream;
            let _ = stream.set_write_timeout(Some(SUBSCRIBER_WRITE_TIMEOUT));
            while let Ok(msg) = ws_rx.recv() {
                let ok = match msg {
                    WsOutMsg::Text(s) => ws::write_text_frame(&mut stream, &s).is_ok(),
                    WsOutMsg::Pong(p) => ws::write_pong_frame(&mut stream, &p).is_ok(),
                    WsOutMsg::Close => {
                        let _ = ws::write_close_frame(&mut stream);
                        false
                    }
                };
                if !ok {
                    break;
                }
            }
            let _ = stream.shutdown(Shutdown::Both);
        })
        .ok();

    // Send initial Status immediately after authentication succeeds.
    let (reply_tx, reply_rx) = mpsc::channel();
    if msg_tx
        .send(DaemonMsg::Rpc {
            cmd: Command::Status,
            reply: reply_tx,
        })
        .is_ok()
        && let Ok(resp) = reply_rx.recv()
        && let Ok(json) = serde_json::to_string(&resp)
        && ws_tx.try_send(WsOutMsg::Text(json)).is_err()
    {
        let _ = close_stream.shutdown(Shutdown::Both);
        return;
    }

    hub.add_ws_sender(ws_tx.clone(), Arc::clone(&close_stream));

    while let Ok(frame) = ws::read_frame(&mut read_stream) {
        match frame {
            WsFrame::Text(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let resp = match serde_json::from_str::<Command>(trimmed) {
                    Ok(Command::Subscribe) => Response::Ok {
                        message: Some("already subscribed".to_string()),
                        state: None,
                    },
                    Ok(Command::Auth { .. }) => Response::Ok {
                        message: Some("already authenticated".to_string()),
                        state: None,
                    },
                    Ok(cmd) => {
                        let (rtx, rrx) = mpsc::channel();
                        if msg_tx.send(DaemonMsg::Rpc { cmd, reply: rtx }).is_ok() {
                            rrx.recv().unwrap_or(Response::Error {
                                error: "daemon closed".to_string(),
                            })
                        } else {
                            Response::Error {
                                error: "daemon shutting down".to_string(),
                            }
                        }
                    }
                    Err(e) => Response::Error {
                        error: format!("invalid command JSON: {e}"),
                    },
                };
                if let Ok(json) = serde_json::to_string(&resp)
                    && ws_tx.try_send(WsOutMsg::Text(json)).is_err()
                {
                    break;
                }
            }
            WsFrame::Ping(payload) => {
                if ws_tx.try_send(WsOutMsg::Pong(payload)).is_err() {
                    break;
                }
            }
            WsFrame::Pong => {}
            WsFrame::Close => {
                let _ = ws_tx.try_send(WsOutMsg::Close);
                break;
            }
        }
    }
}

fn write_json_line<T: serde::Serialize>(stream: &mut UnixStream, value: &T) -> std::io::Result<()> {
    let mut s = serde_json::to_string(value).unwrap_or_default();
    s.push('\n');
    stream.write_all(s.as_bytes())?;
    stream.flush()
}

fn prepare_socket(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create socket dir {}: {e}", parent.display()))?;
    }
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(format!(
                "tiny-dictate daemon is already running on {}",
                path.display()
            ));
        }
        fs::remove_file(path)
            .map_err(|e| format!("failed to remove stale socket {}: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn stalled_subscriber_never_blocks_broadcast_and_gets_disconnected() {
        let (server_end, _stalled_reader) = UnixStream::pair().unwrap();
        let hub = SubscriberHub::default();
        hub.add_unix(server_end);

        let t0 = Instant::now();
        // Flood with large critical events while nobody reads `_stalled_reader`.
        let big_msg = "x".repeat(64 * 1024);
        for _ in 0..200 {
            hub.broadcast(&DaemonEvent::Error {
                message: big_msg.clone(),
            });
        }
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "broadcast blocked on stalled subscriber: {:?}",
            t0.elapsed()
        );
        // Queue overflow on critical event must evict the stalled subscriber.
        let remaining = hub.clients.lock().unwrap().len();
        assert_eq!(remaining, 0, "stalled subscriber was not disconnected");
    }

    #[test]
    fn ws_token_file_is_mode_0600() {
        let tmp = std::env::temp_dir().join(format!(
            "tiny-dictate-tok-test-{}.ws-token",
            std::process::id()
        ));
        let tok = generate_ws_token().unwrap();
        assert_eq!(tok.len(), 64);
        write_ws_token_file(&tmp, &tok).unwrap();
        let mode = fs::metadata(&tmp).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let read_back = fs::read_to_string(&tmp).unwrap();
        assert_eq!(read_back.trim(), tok);
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn slow_ws_client_is_disconnected_on_overflow_and_tcp_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (server, _) = listener.accept().unwrap();
        let mut server_reader = server.try_clone().unwrap();
        let close_stream = Arc::new(server.try_clone().unwrap());
        let (ws_tx, _ws_rx) = mpsc::sync_channel::<WsOutMsg>(2);

        // Keep an extra clone of `ws_tx` just like `handle_ws_client` does!
        let _kept_by_reader_loop = ws_tx.clone();
        let hub = SubscriberHub::default();
        hub.add_ws_sender(ws_tx, close_stream);

        // Overflow the bounded queue with critical events while client isn't draining.
        for _ in 0..8 {
            hub.broadcast(&DaemonEvent::Error {
                message: "overflow".to_string(),
            });
        }
        assert_eq!(hub.clients.lock().unwrap().len(), 0);

        // The TCP stream MUST be shut down so `handle_ws_client`'s read loop terminates
        // and the widget reconnects instead of staying half-open!
        let _ = server_reader.set_read_timeout(Some(Duration::from_millis(500)));
        let mut buf = [0u8; 16];
        let n = server_reader.read(&mut buf).unwrap_or(0);
        assert_eq!(n, 0, "expected EOF on evicted WS TCP stream");
        drop(client);
    }
}
