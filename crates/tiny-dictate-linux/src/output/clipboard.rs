use std::io::Read;
use std::thread;
use wl_clipboard_rs::copy::{
    ClipboardType as CopyClipboardType, MimeType as CopyMimeType, Options, Seat as CopySeat,
    ServeRequests, Source,
};
use wl_clipboard_rs::paste::{
    ClipboardType as PasteClipboardType, MimeType as PasteMimeType, Seat as PasteSeat,
    get_contents,
};
use zbus::blocking::{Connection, Proxy};

const KLIPPER_DEST: &str = "org.kde.klipper";
const KLIPPER_PATH: &str = "/klipper";
const KLIPPER_IFACE: &str = "org.kde.klipper.klipper";

/// Reads the current plain-text Wayland clipboard (if any).
pub fn read_text() -> Option<String> {
    if let Ok((mut pipe, _mime)) = get_contents(
        PasteClipboardType::Regular,
        PasteSeat::Unspecified,
        PasteMimeType::Text,
    ) {
        let mut text = String::new();
        if pipe.read_to_string(&mut text).is_ok() {
            return Some(text);
        }
    }

    read_klipper_dbus()
}

/// Places UTF-8 text onto the Wayland clipboard.
/// For normal copies on KDE Plasma 6, writes directly to Klipper over the session D-Bus
/// via `zbus` (never passing clipboard text on a child process argv/cmdline), falling back
/// to native `wl-clipboard-rs` (`zwlr_data_control`) on non-KDE compositors or when
/// `sensitive == true`.
pub fn write_text(text: &str, sensitive: bool) -> Result<(), String> {
    if !sensitive && write_klipper_dbus(text).is_ok() {
        return Ok(());
    }

    let wl_res = write_wayland(text, sensitive);
    if wl_res.is_ok() {
        return Ok(());
    }

    if sensitive && write_klipper_dbus(text).is_ok() {
        return Ok(());
    }

    wl_res
}

fn read_klipper_dbus() -> Option<String> {
    let conn = Connection::session().ok()?;
    let proxy = Proxy::new(&conn, KLIPPER_DEST, KLIPPER_PATH, KLIPPER_IFACE).ok()?;
    let content: String = proxy.call("getClipboardContents", &()).ok()?;
    if content.is_empty() {
        None
    } else {
        Some(content)
    }
}

fn write_klipper_dbus(text: &str) -> Result<(), String> {
    let conn = Connection::session()
        .map_err(|e| format!("session D-Bus connection failed: {e}"))?;
    let proxy = Proxy::new(&conn, KLIPPER_DEST, KLIPPER_PATH, KLIPPER_IFACE)
        .map_err(|e| format!("klipper D-Bus proxy failed: {e}"))?;
    let _: () = proxy
        .call("setClipboardContents", &(text,))
        .map_err(|e| format!("klipper setClipboardContents failed: {e}"))?;
    Ok(())
}

fn write_wayland(text: &str, sensitive: bool) -> Result<(), String> {
    let mut opts = Options::new();
    opts.clipboard(CopyClipboardType::Regular)
        .seat(CopySeat::All)
        .foreground(true)
        .sensitive(sensitive)
        .serve_requests(ServeRequests::Unlimited);

    let prepared = opts
        .prepare_copy(
            Source::Bytes(text.as_bytes().to_vec().into()),
            CopyMimeType::Text,
        )
        .map_err(|e| format!("failed to set Wayland clipboard: {e}"))?;

    thread::Builder::new()
        .name("wl-clipboard-serve".into())
        .spawn(move || {
            let _ = prepared.serve();
        })
        .map_err(|e| format!("failed to spawn clipboard server thread: {e}"))?;

    Ok(())
}
