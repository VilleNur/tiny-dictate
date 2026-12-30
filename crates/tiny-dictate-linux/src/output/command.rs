use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tiny_dictate_core::pipeline::TranscriptContext;

const HOOK_TIMEOUT: Duration = Duration::from_secs(30);

/// Pipes finalized text into a user-configured shell command for arbitrary custom workflows,
/// with a bounded timeout and process-group cleanup so a stuck hook cannot freeze the daemon.
pub fn run_hook(command: &str, text: &str, ctx: &TranscriptContext) -> Result<(), String> {
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(command)
        .env("TINY_DICTATE_LANG", &ctx.lang)
        .env("TINY_DICTATE_TEXT", text)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);

    if let Some(conf) = ctx.confidence {
        cmd.env("TINY_DICTATE_CONFIDENCE", format!("{conf:.3}"));
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn hook command '{command}': {e}"))?;
    let pgid = child.id();

    if let Some(mut stdin) = child.stdin.take() {
        let payload = text.as_bytes().to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&payload);
            let _ = stdin.flush();
        });
    }

    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err(format!("hook command exited with status {status}"));
                }
                return Ok(());
            }
            Ok(None) => {
                if started.elapsed() >= HOOK_TIMEOUT {
                    kill_group(pgid);
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "hook command timed out after {}s",
                        HOOK_TIMEOUT.as_secs()
                    ));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                kill_group(pgid);
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("failed waiting for hook command: {e}"));
            }
        }
    }
}

fn kill_group(pgid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", "--", &format!("-{pgid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    thread::sleep(Duration::from_millis(150));
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{pgid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
