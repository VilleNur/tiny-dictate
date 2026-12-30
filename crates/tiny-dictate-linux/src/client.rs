use tiny_dictate_core::protocol::{Command, Response};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

pub fn send_command(socket_path: &Path, cmd: &Command) -> Result<Response, String> {
    let mut stream = UnixStream::connect(socket_path).map_err(|e| {
        format!(
            "cannot connect to tiny-dictate daemon at {} ({e}). Is `tiny-dictate daemon` running?",
            socket_path.display()
        )
    })?;

    let mut payload =
        serde_json::to_string(cmd).map_err(|e| format!("failed to encode command: {e}"))?;
    payload.push('\n');
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("failed to send command: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("failed to flush command: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("failed to read daemon response: {e}"))?;

    serde_json::from_str(line.trim())
        .map_err(|e| format!("invalid response from daemon ({e}): {line:?}"))
}

pub fn subscribe(socket_path: &Path) -> Result<(), String> {
    let mut stream = UnixStream::connect(socket_path).map_err(|e| {
        format!(
            "cannot connect to tiny-dictate daemon at {} ({e}). Is `tiny-dictate daemon` running?",
            socket_path.display()
        )
    })?;

    let mut payload = serde_json::to_string(&Command::Subscribe)
        .map_err(|e| format!("failed to encode subscribe: {e}"))?;
    payload.push('\n');
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("failed to send subscribe: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("failed to flush subscribe: {e}"))?;

    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = line.map_err(|e| format!("event stream error: {e}"))?;
        if !line.trim().is_empty() {
            println!("{line}");
        }
    }
    Ok(())
}
