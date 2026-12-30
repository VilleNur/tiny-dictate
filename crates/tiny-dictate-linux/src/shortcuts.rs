//! Native Wayland Hold-to-Talk & Global Shortcuts via `org.freedesktop.portal.GlobalShortcuts`.
//! Opt-in (disabled until enabled in Settings or config.toml) so idle overhead is zero when unused.

use tiny_dictate_core::config::ShortcutsConfig;
use tiny_dictate_core::protocol::Command;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::MatchRule;
use zbus::message::Type as MessageType;

const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const GS_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const REQ_IFACE: &str = "org.freedesktop.portal.Request";
const SESS_IFACE: &str = "org.freedesktop.portal.Session";

#[derive(Debug, Clone, Default)]
pub struct PortalStatus {
    pub active: bool,
    pub error: Option<String>,
}

/// Handle to a running GlobalShortcuts portal listener thread.
pub struct PortalShortcuts {
    stop_flag: Arc<AtomicBool>,
    session_path: Arc<Mutex<Option<String>>>,
    status: Arc<Mutex<PortalStatus>>,
}

impl PortalShortcuts {
    pub fn start<F>(cfg: ShortcutsConfig, on_cmd: F) -> Self
    where
        F: Fn(Command) + Send + 'static,
    {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let session_path: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let status = Arc::new(Mutex::new(PortalStatus::default()));

        let t_stop = Arc::clone(&stop_flag);
        let t_session = Arc::clone(&session_path);
        let t_status = Arc::clone(&status);

        thread::Builder::new()
            .name("portal-global-shortcuts".into())
            .spawn(move || {
                match run_portal_loop(&cfg, &t_stop, &t_session, &t_status, on_cmd) {
                    Ok(()) => {
                        if let Ok(mut st) = t_status.lock() {
                            st.active = false;
                        }
                    }
                    Err(err) => {
                        eprintln!("[shortcuts] portal stopped: {err}");
                        if let Ok(mut st) = t_status.lock() {
                            st.active = false;
                            st.error = Some(err);
                        }
                    }
                }
            })
            .ok();

        Self {
            stop_flag,
            session_path,
            status,
        }
    }

    pub fn status(&self) -> PortalStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.session_path.lock()
            && let Some(path) = guard.take()
        {
            // Closing the portal session unblocks the signal listener cleanly.
            if let Ok(conn) = Connection::session()
                && let Ok(p) = Proxy::new(&conn, PORTAL_BUS, path.as_str(), SESS_IFACE)
            {
                let _: Result<(), _> = p.call("Close", &());
            }
        }
        if let Ok(mut st) = self.status.lock() {
            st.active = false;
        }
    }
}

impl Drop for PortalShortcuts {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_portal_loop<F>(
    cfg: &ShortcutsConfig,
    stop_flag: &AtomicBool,
    session_slot: &Mutex<Option<String>>,
    status_slot: &Mutex<PortalStatus>,
    on_cmd: F,
) -> Result<(), String>
where
    F: Fn(Command),
{
    let conn = Connection::session()
        .map_err(|e| format!("cannot connect to session D-Bus: {e}"))?;
    let sender = conn
        .unique_name()
        .ok_or_else(|| "missing D-Bus unique name".to_string())?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");

    let proxy = Proxy::new(&conn, PORTAL_BUS, PORTAL_PATH, GS_IFACE)
        .map_err(|e| format!("failed creating GlobalShortcuts proxy: {e}"))?;

    // 1. CreateSession
    let req_tok = format!("td_create_{}", std::process::id());
    let sess_tok = format!("td_sess_{}", std::process::id());
    let expected_req = format!("/org/freedesktop/portal/desktop/request/{sender}/{req_tok}");
    let req_rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface(REQ_IFACE)
        .map_err(|e| e.to_string())?
        .member("Response")
        .map_err(|e| e.to_string())?
        .path(expected_req.as_str())
        .map_err(|e| e.to_string())?
        .build();
    let mut req_iter = MessageIterator::for_match_rule(req_rule, &conn, Some(8))
        .map_err(|e| format!("failed subscribing to CreateSession response: {e}"))?;

    let mut create_opts: HashMap<&str, Value<'_>> = HashMap::new();
    create_opts.insert("handle_token", Value::from(req_tok.as_str()));
    create_opts.insert("session_handle_token", Value::from(sess_tok.as_str()));

    let _handle: OwnedObjectPath = proxy
        .call("CreateSession", &(create_opts,))
        .map_err(|e| format!("GlobalShortcuts.CreateSession failed: {e}"))?;

    let (code, results) = wait_request_response(&mut req_iter)?;
    if code != 0 {
        return Err(format!("CreateSession cancelled/rejected (code {code})"));
    }
    let session_handle = results
        .get("session_handle")
        .and_then(|v| v.downcast_ref::<String>().ok())
        .ok_or_else(|| "CreateSession response missing session_handle".to_string())?;

    if let Ok(mut guard) = session_slot.lock() {
        *guard = Some(session_handle.clone());
    }

    // 2. Check existing shortcuts via ListShortcuts; only call BindShortcuts if none are bound yet.
    let existing = list_shortcuts(&conn, &proxy, &sender, &session_handle).unwrap_or_default();
    if existing.is_empty() {
        bind_shortcuts(&conn, &proxy, &sender, &session_handle, cfg)?;
    }

    if let Ok(mut st) = status_slot.lock() {
        st.active = true;
        st.error = None;
    }
    eprintln!("[shortcuts] GlobalShortcuts portal active ({session_handle})");

    // 3. Subscribe to Activated / Deactivated signals for this session.
    let sig_rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface(GS_IFACE)
        .map_err(|e| e.to_string())?
        .path(PORTAL_PATH)
        .map_err(|e| e.to_string())?
        .build();
    let iter = MessageIterator::for_match_rule(sig_rule, &conn, Some(32))
        .map_err(|e| format!("failed subscribing to GlobalShortcuts signals: {e}"))?;

    for msg_res in iter {
        if stop_flag.load(Ordering::SeqCst) {
            break;
        }
        let Ok(msg) = msg_res else {
            break;
        };
        let header = msg.header();
        let member = header.member().map(|m| m.as_str()).unwrap_or("");
        if member != "Activated" && member != "Deactivated" {
            continue;
        }
        let Ok((sig_sess, shortcut_id, _ts, _opts)) =
            msg.body().deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>()
        else {
            continue;
        };
        if sig_sess.as_str() != session_handle {
            continue;
        }

        match (member, shortcut_id.as_str()) {
            ("Activated", "push_to_talk") => on_cmd(Command::Start {
                lang: None,
                auto_stop: Some(false),
            }),
            ("Deactivated", "push_to_talk") => on_cmd(Command::Stop),
            ("Activated", "toggle_dictation") => on_cmd(Command::Toggle {
                lang: None,
                auto_stop: None,
            }),
            ("Activated", "cycle_language") => on_cmd(Command::CycleLang),
            ("Activated", "capture_attachment") => on_cmd(Command::CaptureScreenshot {
                entry_id: None,
                title: None,
                comment: None,
            }),
            _ => {}
        }
    }

    Ok(())
}

fn list_shortcuts(
    conn: &Connection,
    proxy: &Proxy<'_>,
    sender: &str,
    session_handle: &str,
) -> Result<Vec<String>, String> {
    let tok = format!("td_list_{}", std::process::id());
    let expected = format!("/org/freedesktop/portal/desktop/request/{sender}/{tok}");
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface(REQ_IFACE)
        .map_err(|e| e.to_string())?
        .member("Response")
        .map_err(|e| e.to_string())?
        .path(expected.as_str())
        .map_err(|e| e.to_string())?
        .build();
    let mut iter = MessageIterator::for_match_rule(rule, conn, Some(8))
        .map_err(|e| e.to_string())?;

    let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
    opts.insert("handle_token", Value::from(tok.as_str()));
    let sess_path = ObjectPath::try_from(session_handle).map_err(|e| e.to_string())?;
    let _h: OwnedObjectPath = proxy
        .call("ListShortcuts", &(sess_path, opts))
        .map_err(|e| e.to_string())?;

    let (code, results) = wait_request_response(&mut iter)?;
    if code != 0 {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    if let Some(val) = results.get("shortcuts")
        && let Ok(list) = <Vec<(String, HashMap<String, OwnedValue>)>>::try_from(val.try_clone().map_err(|e| e.to_string())?)
    {
        for (id, _) in list {
            ids.push(id);
        }
    }
    Ok(ids)
}

fn bind_shortcuts(
    conn: &Connection,
    proxy: &Proxy<'_>,
    sender: &str,
    session_handle: &str,
    cfg: &ShortcutsConfig,
) -> Result<(), String> {
    let tok = format!("td_bind_{}", std::process::id());
    let expected = format!("/org/freedesktop/portal/desktop/request/{sender}/{tok}");
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface(REQ_IFACE)
        .map_err(|e| e.to_string())?
        .member("Response")
        .map_err(|e| e.to_string())?
        .path(expected.as_str())
        .map_err(|e| e.to_string())?
        .build();
    let mut iter = MessageIterator::for_match_rule(rule, conn, Some(8))
        .map_err(|e| format!("failed subscribing to BindShortcuts response: {e}"))?;

    let mut ptt_meta: HashMap<&str, Value<'_>> = HashMap::new();
    ptt_meta.insert("description", Value::from("Hold to Talk (Tiny Dictate)"));
    if !cfg.ptt_trigger.trim().is_empty() {
        ptt_meta.insert("preferred_trigger", Value::from(cfg.ptt_trigger.trim()));
    }

    let mut toggle_meta: HashMap<&str, Value<'_>> = HashMap::new();
    toggle_meta.insert("description", Value::from("Toggle Dictation (Tiny Dictate)"));
    if !cfg.toggle_trigger.trim().is_empty() {
        toggle_meta.insert("preferred_trigger", Value::from(cfg.toggle_trigger.trim()));
    }

    let mut cycle_meta: HashMap<&str, Value<'_>> = HashMap::new();
    cycle_meta.insert("description", Value::from("Cycle Language (Tiny Dictate)"));
    if !cfg.cycle_lang_trigger.trim().is_empty() {
        cycle_meta.insert(
            "preferred_trigger",
            Value::from(cfg.cycle_lang_trigger.trim()),
        );
    }

    let mut shortcuts: Vec<(&str, HashMap<&str, Value<'_>>)> = vec![
        ("push_to_talk", ptt_meta),
        ("toggle_dictation", toggle_meta),
        ("cycle_language", cycle_meta),
    ];

    if cfg.capture_attachment_enabled {
        let mut cap_meta: HashMap<&str, Value<'_>> = HashMap::new();
        cap_meta.insert(
            "description",
            Value::from("Capture Meeting Screenshot (Tiny Dictate)"),
        );
        let trig = cfg.capture_attachment_trigger.trim();
        // Keep the attachment-capture trigger opt-in and avoid conflicting with reserved desktop shortcuts.
        if !trig.is_empty() && !trig.eq_ignore_ascii_case("LOGO+ALT+a") {
            cap_meta.insert("preferred_trigger", Value::from(trig));
        }
        shortcuts.push(("capture_attachment", cap_meta));
    }

    let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
    opts.insert("handle_token", Value::from(tok.as_str()));
    let sess_path = ObjectPath::try_from(session_handle).map_err(|e| e.to_string())?;

    let _h: OwnedObjectPath = proxy
        .call("BindShortcuts", &(sess_path, shortcuts, "", opts))
        .map_err(|e| format!("GlobalShortcuts.BindShortcuts failed: {e}"))?;

    let (code, _) = wait_request_response(&mut iter)?;
    if code != 0 {
        return Err(format!("BindShortcuts dismissed by user (code {code})"));
    }
    Ok(())
}

fn wait_request_response(
    iter: &mut MessageIterator,
) -> Result<(u32, HashMap<String, OwnedValue>), String> {
    for msg_res in iter {
        let msg = msg_res.map_err(|e| format!("D-Bus signal read error: {e}"))?;
        if let Ok((code, map)) = msg
            .body()
            .deserialize::<(u32, HashMap<String, OwnedValue>)>()
        {
            return Ok((code, map));
        }
    }
    Err("portal request stream closed before Response".to_string())
}
