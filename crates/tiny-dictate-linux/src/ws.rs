//! Minimal RFC 6455 localhost WebSocket server using only Rust stdlib (zero extra dependencies).
//! Shares the exact same NDJSON `Command` / `Response` / `DaemonEvent` protocol as the Unix socket,
//! allowing QML (`QtWebSockets`) and local overlays to connect with zero polling.
//!
//! Security hardening:
//! - Rejects any HTTP Upgrade request containing an `Origin` header (blocks browser CSRF/CSWSH).
//! - Requires `Host` to match `127.0.0.1:<port>` or `localhost:<port>`.
//! - Bounds total HTTP handshake header bytes and line count before parsing.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// 2 MiB limit supports saving multi-hour cleaned meeting transcripts over localhost WS.
const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
/// Maximum total HTTP handshake bytes accepted (prevents memory exhaustion on unauthenticated sockets).
const MAX_HANDSHAKE_BYTES: usize = 8 * 1024;
const MAX_HANDSHAKE_LINES: usize = 64;

/// Performs an RFC 6455 HTTP/1.1 Upgrade handshake on an accepted TCP stream.
/// Enforces localhost `Host`, absence of `Origin`, and bounded header size.
pub fn handshake(stream: &mut TcpStream, expected_port: u16) -> Result<(), String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let read_clone = stream
        .try_clone()
        .map_err(|e| format!("ws clone failed: {e}"))?;
    let mut reader = BufReader::new(read_clone.take((MAX_HANDSHAKE_BYTES + 1) as u64));

    let mut total_bytes = 0usize;
    let mut request_line = String::new();
    let n = reader
        .read_line(&mut request_line)
        .map_err(|e| format!("ws read request line failed: {e}"))?;
    total_bytes += n;
    if total_bytes > MAX_HANDSHAKE_BYTES || !request_line.ends_with('\n') {
        let _ = stream.write_all(b"HTTP/1.1 431 Request Header Fields Too Large\r\n\r\n");
        return Err("ws handshake header too large".to_string());
    }
    if !request_line.starts_with("GET ") {
        let _ = stream.write_all(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n");
        return Err("not a GET request".to_string());
    }

    let mut ws_key: Option<String> = None;
    let mut host_header: Option<String> = None;
    let mut has_origin = false;
    let mut lines = 0usize;

    loop {
        lines += 1;
        if lines > MAX_HANDSHAKE_LINES {
            let _ = stream.write_all(b"HTTP/1.1 431 Request Header Fields Too Large\r\n\r\n");
            return Err("too many ws handshake headers".to_string());
        }
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("ws read header failed: {e}"))?;
        total_bytes += n;
        if total_bytes > MAX_HANDSHAKE_BYTES {
            let _ = stream.write_all(b"HTTP/1.1 431 Request Header Fields Too Large\r\n\r\n");
            return Err("ws handshake headers exceed limit".to_string());
        }
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("Origin") {
                has_origin = true;
            } else if name.eq_ignore_ascii_case("Host") {
                host_header = Some(value.to_string());
            } else if name.eq_ignore_ascii_case("Sec-WebSocket-Key") {
                ws_key = Some(value.to_string());
            }
        }
    }

    if has_origin {
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n");
        return Err("rejected WebSocket upgrade with Origin header".to_string());
    }

    let valid_host = host_header.as_deref().is_some_and(|h| {
        let lower = h.to_ascii_lowercase();
        lower == format!("127.0.0.1:{expected_port}")
            || lower == format!("localhost:{expected_port}")
    });
    if !valid_host {
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n");
        return Err(format!(
            "rejected WebSocket upgrade with invalid Host header: {:?}",
            host_header
        ));
    }

    let Some(key) = ws_key else {
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
        return Err("missing Sec-WebSocket-Key".to_string());
    };

    let accept = compute_accept_key(&key);
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    let res = stream
        .write_all(response.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|e| format!("ws handshake write failed: {e}"));
    let _ = stream.set_read_timeout(None);
    res
}

#[derive(Debug, PartialEq, Eq)]
pub enum WsFrame {
    Text(String),
    Ping(Vec<u8>),
    Pong,
    Close,
}

/// Reads a single logical RFC 6455 message from the client, reassembling fragmented text frames
/// up to `MAX_FRAME_BYTES` and handling control frames cleanly.
pub fn read_frame(stream: &mut TcpStream) -> std::io::Result<WsFrame> {
    let mut fragmented: Option<Vec<u8>> = None;

    loop {
        let (fin, opcode, payload) = read_raw_frame(stream)?;

        // Control frames (Close/Ping/Pong) must not be fragmented and may appear between fragments.
        if opcode >= 0x8 {
            if !fin || payload.len() > 125 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "invalid ws control frame",
                ));
            }
            match opcode {
                0x8 => return Ok(WsFrame::Close),
                0x9 => {
                    if fragmented.is_some() {
                        // Reply inline to keep fragmented stream alive, then continue reassembly.
                        let _ = write_pong_frame(stream, &payload);
                        continue;
                    }
                    return Ok(WsFrame::Ping(payload));
                }
                0xA => {
                    if fragmented.is_some() {
                        continue;
                    }
                    return Ok(WsFrame::Pong);
                }
                _ => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "unsupported ws control opcode",
                    ));
                }
            }
        }

        match opcode {
            0x1 => {
                if fragmented.is_some() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "unexpected text frame during fragmented message",
                    ));
                }
                if fin {
                    let text = String::from_utf8(payload).map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "invalid utf8 in ws text",
                        )
                    })?;
                    return Ok(WsFrame::Text(text));
                }
                fragmented = Some(payload);
            }
            0x0 => {
                let Some(buf) = fragmented.as_mut() else {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "unexpected continuation frame without initial frame",
                    ));
                };
                if buf.len().saturating_add(payload.len()) > MAX_FRAME_BYTES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "fragmented ws message exceeds limit",
                    ));
                }
                buf.extend_from_slice(&payload);
                if fin {
                    let full = fragmented.take().unwrap_or_default();
                    let text = String::from_utf8(full).map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "invalid utf8 in fragmented ws text",
                        )
                    })?;
                    return Ok(WsFrame::Text(text));
                }
            }
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "unsupported ws data opcode",
                ));
            }
        }
    }
}

fn read_raw_frame(stream: &mut TcpStream) -> std::io::Result<(bool, u8, Vec<u8>)> {
    let mut header = [0u8; 2];
    stream.read_exact(&mut header)?;

    let fin = (header[0] & 0x80) != 0;
    let opcode = header[0] & 0x0F;
    let masked = (header[1] & 0x80) != 0;
    let mut payload_len = (header[1] & 0x7F) as usize;

    if payload_len == 126 {
        let mut ext = [0u8; 2];
        stream.read_exact(&mut ext)?;
        payload_len = u16::from_be_bytes(ext) as usize;
    } else if payload_len == 127 {
        let mut ext = [0u8; 8];
        stream.read_exact(&mut ext)?;
        let len64 = u64::from_be_bytes(ext);
        if len64 > MAX_FRAME_BYTES as u64 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "ws frame too large",
            ));
        }
        payload_len = len64 as usize;
    }

    if payload_len > MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "ws frame exceeds limit",
        ));
    }

    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask)?;
    }

    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        stream.read_exact(&mut payload)?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
        }
    }

    Ok((fin, opcode, payload))
}

/// Writes an unmasked server-to-client RFC 6455 text frame.
pub fn write_text_frame(stream: &mut TcpStream, text: &str) -> std::io::Result<()> {
    write_frame(stream, 0x1, text.as_bytes())
}

pub fn write_pong_frame(stream: &mut TcpStream, payload: &[u8]) -> std::io::Result<()> {
    write_frame(stream, 0xA, payload)
}

pub fn write_close_frame(stream: &mut TcpStream) -> std::io::Result<()> {
    write_frame(stream, 0x8, &[])
}

fn write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let len = payload.len();
    let mut head = Vec::with_capacity(10);
    head.push(0x80 | (opcode & 0x0F)); // FIN = 1
    if len <= 125 {
        head.push(len as u8);
    } else if len <= 65535 {
        head.push(126);
        head.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        head.push(127);
        head.extend_from_slice(&(len as u64).to_be_bytes());
    }
    stream.write_all(&head)?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    stream.flush()
}

/// RFC 6455 `Sec-WebSocket-Accept = base64(SHA-1(key + GUID))`.
pub fn compute_accept_key(client_key: &str) -> String {
    let mut input = String::with_capacity(client_key.len() + WS_GUID.len());
    input.push_str(client_key);
    input.push_str(WS_GUID);
    let digest = sha1(input.as_bytes());
    base64_encode(&digest)
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn run_handshake_case(raw_req: &str) -> (Result<(), String>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let req = raw_req.replace("{PORT}", &port.to_string());
        let client_handle = thread::spawn(move || {
            let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let _ = client.set_read_timeout(Some(Duration::from_secs(2)));
            client.write_all(req.as_bytes()).unwrap();
            client.flush().unwrap();
            let mut resp = vec![0u8; 512];
            let n = client.read(&mut resp).unwrap_or(0);
            String::from_utf8_lossy(&resp[..n]).into_owned()
        });
        let (mut server, _) = listener.accept().unwrap();
        let res = handshake(&mut server, port);
        drop(server);
        let resp = client_handle.join().unwrap();
        (res, resp)
    }

    #[test]
    fn rfc6455_accept_key_vector() {
        // Official test vector from RFC 6455 Section 1.3
        assert_eq!(
            compute_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn rejects_origin_header_and_bad_host() {
        let (res, resp) = run_handshake_case(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nOrigin: https://evil.example\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        );
        assert!(res.is_err());
        assert!(resp.starts_with("HTTP/1.1 403"));

        let (res_host, resp_host) = run_handshake_case(
            "GET / HTTP/1.1\r\nHost: evil.example:{PORT}\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        );
        assert!(res_host.is_err());
        assert!(resp_host.starts_with("HTTP/1.1 403"));
    }

    #[test]
    fn rejects_oversized_handshake_headers() {
        let huge = "X-Pad: ".to_string() + &"A".repeat(MAX_HANDSHAKE_BYTES + 256);
        let req = format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{{PORT}}\r\n{huge}\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        let (res, resp) = run_handshake_case(&req);
        assert!(res.is_err());
        assert!(resp.starts_with("HTTP/1.1 431"));
    }

    #[test]
    fn accepts_valid_localhost_handshake_and_reassembles_fragmented_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let req = format!(
                "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            );
            client.write_all(req.as_bytes()).unwrap();
            let mut resp = [0u8; 256];
            let n = client.read(&mut resp).unwrap();
            assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 101"));

            // Send fragmented unmasked text: "hello " (FIN=0, op=1) + "world" (FIN=1, op=0)
            client.write_all(&[0x01, 6]).unwrap();
            client.write_all(b"hello ").unwrap();
            client.write_all(&[0x80, 5]).unwrap();
            client.write_all(b"world").unwrap();
            client.flush().unwrap();
        });
        let (mut server, _) = listener.accept().unwrap();
        handshake(&mut server, port).unwrap();
        let frame = read_frame(&mut server).unwrap();
        assert_eq!(frame, WsFrame::Text("hello world".to_string()));
        handle.join().unwrap();
    }
}
