use super::*;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};

const MAX_HEADER_BYTES: usize = 8192;
const MAX_BODY_BYTES: usize = 16384;

pub(super) fn spawn_webhook_server(ctrl: Arc<Mutex<SharedAiControl>>, stop: Arc<AtomicBool>) {
    let _ = spawn_webhook_server_on("127.0.0.1:17440", ctrl, stop);
}

pub(super) fn spawn_webhook_server_on(
    addr: &str,
    ctrl: Arc<Mutex<SharedAiControl>>,
    stop: Arc<AtomicBool>,
) -> Option<SocketAddr> {
    let listener = TcpListener::bind(addr).ok()?;
    let local_addr = listener.local_addr().ok()?;
    listener.set_nonblocking(true).ok()?;
    thread::spawn(move || {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{WSAPoll, POLLRDNORM, WSAPOLLFD};
        let mut socket = WSAPOLLFD {
            fd: listener.as_raw_socket() as _,
            events: POLLRDNORM,
            revents: 0,
        };
        while !stop.load(Ordering::Acquire) {
            // Wait for readiness, with a bounded shutdown delay.
            let ready = unsafe { WSAPoll(&mut socket, 1, 1000) };
            if ready < 0 {
                thread::sleep(Duration::from_millis(200));
                continue;
            }
            if ready == 0 || stop.load(Ordering::Acquire) {
                continue;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    handle_webhook_stream(&mut stream, &ctrl);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(_) => thread::sleep(Duration::from_millis(100)),
            }
        }
    });
    Some(local_addr)
}

fn send_http(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.shutdown(std::net::Shutdown::Write);
    // Closing a socket with unread input can reset it on Windows and lose the 4xx.
    // Drain only buffered bytes, never wait for a client to finish an invalid request.
    if status != "200 OK" && stream.set_nonblocking(true).is_ok() {
        let mut scratch = [0; 2048];
        for _ in 0..(MAX_HEADER_BYTES + MAX_BODY_BYTES) / scratch.len() {
            if !matches!(stream.read(&mut scratch), Ok(n) if n > 0) {
                break;
            }
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        return Some((i, i + 4));
    }
    if let Some(i) = buf.windows(2).position(|w| w == b"\n\n") {
        return Some((i, i + 2));
    }
    None
}

enum ChunkedStatus {
    Complete(Vec<u8>),
    Incomplete,
    Invalid,
    TooLarge,
}

fn decode_chunked(buf: &[u8]) -> ChunkedStatus {
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let Some(rel_end) = buf[pos..].windows(2).position(|w| w == b"\r\n") else {
            return ChunkedStatus::Incomplete;
        };
        let line_bytes = &buf[pos..pos + rel_end];
        let Ok(line) = std::str::from_utf8(line_bytes) else {
            return ChunkedStatus::Invalid;
        };
        let hex = line.split(';').next().unwrap_or("");
        if !hex.as_bytes().iter().all(u8::is_ascii_hexdigit) {
            return ChunkedStatus::Invalid;
        }
        let Ok(size) = usize::from_str_radix(hex, 16) else {
            return ChunkedStatus::Invalid;
        };
        pos += rel_end + 2;
        if size == 0 {
            // Trailers can carry metadata, but cannot redefine framing.
            loop {
                let Some(end) = buf[pos..].windows(2).position(|w| w == b"\r\n") else {
                    return ChunkedStatus::Incomplete;
                };
                if end == 0 {
                    return if pos + 2 == buf.len() {
                        ChunkedStatus::Complete(out)
                    } else {
                        ChunkedStatus::Invalid
                    };
                }
                let Some((key, _)) = std::str::from_utf8(&buf[pos..pos + end])
                    .ok()
                    .and_then(|line| line.split_once(':'))
                else {
                    return ChunkedStatus::Invalid;
                };
                if key.is_empty()
                    || key.trim() != key
                    || key.eq_ignore_ascii_case("content-length")
                    || key.eq_ignore_ascii_case("transfer-encoding")
                {
                    return ChunkedStatus::Invalid;
                }
                pos += end + 2;
            }
        }
        if out.len().saturating_add(size) > MAX_BODY_BYTES {
            return ChunkedStatus::TooLarge;
        }
        if buf.len().saturating_sub(pos) < size + 2 {
            return ChunkedStatus::Incomplete;
        }
        out.extend_from_slice(&buf[pos..pos + size]);
        pos += size;
        if &buf[pos..pos + 2] != b"\r\n" {
            return ChunkedStatus::Invalid;
        }
        pos += 2;
    }
}

fn parse_webhook_payload(body: &str) -> Option<WebhookOverride> {
    let j = JsonParser::parse_complete(body)?;
    let state = match j
        .get("state")?
        .as_str()?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "working" | "running" => AI_STATE_WORKING,
        "ready" | "done" => AI_STATE_READY,
        "attn" | "wait" | "error" => AI_STATE_ATTN,
        "standby" | "idle" | "clear" | "off" | "none" => AI_STATE_STANDBY,
        _ => return None,
    };

    let headline = match j.get("headline") {
        None => None,
        Some(v) => {
            let h = v.as_str()?;
            let clean = sanitize_field(h, 28);
            (!clean.is_empty()).then_some(clean)
        }
    };

    let agent = match j.get("agent") {
        None => None,
        Some(v) => {
            let a = v.as_str()?.trim().to_ascii_lowercase();
            (!a.is_empty()).then_some(a)
        }
    };

    if state == AI_STATE_STANDBY {
        return Some(WebhookOverride::default());
    }
    Some(WebhookOverride {
        state: Some(state),
        headline,
        agent,
        until: Some(Instant::now() + Duration::from_secs(90)),
    })
}

fn read_more(
    stream: &mut TcpStream,
    buf: &mut Vec<u8>,
    deadline: Instant,
    max_len: usize,
) -> Result<usize, &'static str> {
    let mut tmp = [0u8; 2048];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err("408 Request Timeout");
        }
        let rem = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(500));
        stream
            .set_read_timeout(Some(rem))
            .map_err(|_| "500 Internal Server Error")?;
        match stream.read(&mut tmp) {
            Ok(0) => return Ok(0),
            Ok(n) => {
                if buf.len().saturating_add(n) > max_len {
                    return Err("413 Payload Too Large");
                }
                buf.extend_from_slice(&tmp[..n]);
                return Ok(n);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if Instant::now() >= deadline {
                    return Err("408 Request Timeout");
                }
                continue;
            }
            Err(_) => return Err("400 Bad Request"),
        }
    }
}

pub(super) fn handle_webhook_stream(stream: &mut TcpStream, ctrl: &Arc<Mutex<SharedAiControl>>) {
    // On Windows, a TcpStream accepted from a non-blocking TcpListener inherits
    // non-blocking mode. Explicitly switch it back to blocking so read timeouts work.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let deadline = Instant::now() + Duration::from_secs(2);

    let mut raw = Vec::with_capacity(512);
    let (hdr_end, body_start) = loop {
        if let Some(pos) = find_header_end(&raw) {
            if pos.1 > MAX_HEADER_BYTES {
                send_http(
                    stream,
                    "431 Request Header Fields Too Large",
                    "Header Too Large",
                );
                return;
            }
            break pos;
        }
        if raw.len() >= MAX_HEADER_BYTES {
            send_http(stream, "400 Bad Request", "Header Too Large");
            return;
        }
        match read_more(
            stream,
            &mut raw,
            deadline,
            MAX_HEADER_BYTES + MAX_BODY_BYTES,
        ) {
            Ok(0) => {
                send_http(stream, "400 Bad Request", "Incomplete Request");
                return;
            }
            Ok(_) => {}
            Err(status) => {
                send_http(stream, status, status);
                return;
            }
        }
    };

    let Ok(header_str) = std::str::from_utf8(&raw[..hdr_end]) else {
        send_http(stream, "400 Bad Request", "Invalid Header Encoding");
        return;
    };
    let mut lines = header_str.lines();
    let Some(req_line) = lines.next() else {
        send_http(stream, "400 Bad Request", "Missing Request Line");
        return;
    };
    let mut req_parts = req_line.split_whitespace();
    let Some(method) = req_parts.next() else {
        send_http(stream, "400 Bad Request", "Malformed Request Line");
        return;
    };
    let Some(target) = req_parts.next() else {
        send_http(stream, "400 Bad Request", "Malformed Request Line");
        return;
    };
    if !matches!(req_parts.next(), Some("HTTP/1.1" | "HTTP/1.0")) || req_parts.next().is_some() {
        send_http(stream, "400 Bad Request", "Invalid HTTP Version");
        return;
    }
    if method != "POST" {
        send_http(stream, "405 Method Not Allowed", "Method Not Allowed");
        return;
    }
    let path = target.split('?').next().unwrap_or(target);
    if !matches!(path, "/ai" | "/ai/" | "/") {
        send_http(stream, "404 Not Found", "Not Found");
        return;
    }

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    let mut expect_continue = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            send_http(stream, "400 Bad Request", "Malformed Header");
            return;
        };
        if name.is_empty() || name.bytes().any(|b| !b.is_ascii_graphic()) {
            send_http(stream, "400 Bad Request", "Invalid Header Name");
            return;
        }
        if name.eq_ignore_ascii_case("origin") || name.eq_ignore_ascii_case("sec-fetch-site") {
            send_http(stream, "403 Forbidden", "Browser Cross-Origin Blocked");
            return;
        }
        let value = value.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("content-length") {
            let Ok(len) = value.parse::<usize>() else {
                send_http(stream, "400 Bad Request", "Invalid Content-Length");
                return;
            };
            if content_length.is_some() || !value.as_bytes().iter().all(u8::is_ascii_digit) {
                send_http(stream, "400 Bad Request", "Conflicting Content-Length");
                return;
            }
            if len > MAX_BODY_BYTES {
                send_http(stream, "413 Payload Too Large", "Payload Too Large");
                return;
            }
            content_length = Some(len);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.eq_ignore_ascii_case("chunked") {
                send_http(stream, "400 Bad Request", "Invalid Transfer-Encoding");
                return;
            }
            chunked = true;
        } else if name.eq_ignore_ascii_case("expect") {
            if !value.eq_ignore_ascii_case("100-continue") {
                send_http(stream, "417 Expectation Failed", "Invalid Expect");
                return;
            }
            expect_continue = true;
        }
    }

    if chunked && content_length.is_some() {
        send_http(stream, "400 Bad Request", "Ambiguous Message Length");
        return;
    }
    let mut body = raw.split_off(body_start);
    if expect_continue && (chunked || content_length.is_some_and(|n| body.len() < n)) {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = stream.flush();
    }

    let body_bytes: Vec<u8> = if chunked {
        loop {
            match decode_chunked(&body) {
                ChunkedStatus::Complete(decoded) => break decoded,
                ChunkedStatus::Invalid => {
                    send_http(stream, "400 Bad Request", "Invalid Chunked Body");
                    return;
                }
                ChunkedStatus::TooLarge => {
                    send_http(stream, "413 Payload Too Large", "Payload Too Large");
                    return;
                }
                ChunkedStatus::Incomplete => {
                    match read_more(stream, &mut body, deadline, MAX_BODY_BYTES + 2048) {
                        Ok(0) => {
                            send_http(stream, "400 Bad Request", "Truncated Chunked Body");
                            return;
                        }
                        Ok(_) => {}
                        Err(status) => {
                            send_http(stream, status, status);
                            return;
                        }
                    }
                }
            }
        }
    } else if let Some(expected) = content_length {
        while body.len() < expected {
            match read_more(stream, &mut body, deadline, MAX_BODY_BYTES) {
                Ok(0) => {
                    send_http(stream, "400 Bad Request", "Truncated Body");
                    return;
                }
                Ok(_) => {}
                Err(status) => {
                    send_http(stream, status, status);
                    return;
                }
            }
        }
        if body.len() != expected {
            send_http(stream, "400 Bad Request", "Unexpected Data After Body");
            return;
        }
        body
    } else {
        send_http(stream, "411 Length Required", "Missing Content-Length");
        return;
    };

    let Ok(body_str) = std::str::from_utf8(&body_bytes) else {
        send_http(stream, "400 Bad Request", "Invalid UTF-8 Body");
        return;
    };
    let Some(override_val) = parse_webhook_payload(body_str) else {
        send_http(stream, "400 Bad Request", "Invalid JSON Payload");
        return;
    };

    {
        let mut c = ctrl.lock().unwrap_or_else(|e| e.into_inner());
        c.webhook = override_val;
        c.acked = false;
        c.resync();
    }
    send_http(stream, "200 OK", "OK");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Shutdown;

    fn exchange(ctrl: &Arc<Mutex<SharedAiControl>>, request: &[u8], finish: bool) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        client.write_all(request).unwrap();
        if finish {
            client.shutdown(Shutdown::Write).unwrap();
        }
        handle_webhook_stream(&mut server, ctrl);
        drop(server);
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        response
    }

    fn post(body: &[u8]) -> Vec<u8> {
        let mut req = format!(
            "POST /ai HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        req.extend_from_slice(body);
        req
    }

    #[test]
    fn rejected_requests_preserve_entire_notification() {
        let ctrl = Arc::new(Mutex::new(SharedAiControl::default()));
        let good = post(br#"{"state":"done","agent":"codex","headline":"previous"}"#);
        assert!(exchange(&ctrl, &good, true).starts_with("HTTP/1.1 200"));
        let until = {
            let mut c = ctrl.lock().unwrap();
            c.acked = true;
            c.force_resync = false;
            c.webhook.until.unwrap()
        };
        let mut bad = vec![
            post(br#"{"state":"running"} garbage"#),
            post(br#"{"agent":"gemini"}"#),
            post(br#"{"headline":"oops"}"#),
            post(br#"{"state":"???"}"#),
            post(br#"{"state":"ready","agent":null}"#),
            post(br#"{"state":"ready","headline":42}"#),
            post(br#"{"state":"ready","state":"idle"}"#),
            post(br#"{"state":"ready","headline":"\q"}"#),
            post(br#"{"state":"ready","extra":01}"#),
            post(b"{\"state\":\"ready\",\"headline\":\"\xff\"}"),
            post(
                format!(
                    r#"{{"state":"ready","x":{}0{}}}"#,
                    "[".repeat(256),
                    "]".repeat(256)
                )
                .as_bytes(),
            ),
        ];
        let body = r#"{"state":"idle"}"#;
        assert_eq!(body.len(), 16);
        for headers in [
            "Content-Length: 16\r\nContent-Length: 16",
            "Content-Length: 16\r\nContent-Length: 18",
            "Content-Length: +16",
            "Content-Length: 17",
            "Content-Length: 16385",
            "Content-Length: 16\r\nTransfer-Encoding: chunked",
            "Transfer-Encoding: not-chunked",
            "Host: localhost",
        ] {
            bad.push(format!("POST /ai HTTP/1.1\r\n{headers}\r\n\r\n{body}").into_bytes());
        }
        bad.push(
            format!(
                "POST /ai HTTP/1.1\r\nX: {}\r\nContent-Length: 16\r\n\r\n{body}",
                "x".repeat(MAX_HEADER_BYTES - 40)
            )
            .into_bytes(),
        );
        bad.push(
            format!("POST /ai HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n10\r\n{body}\r\n0\r\n")
                .into_bytes(),
        );
        for (i, request) in bad.iter().enumerate() {
            let response = exchange(&ctrl, request, true);
            assert!(response.starts_with("HTTP/1.1 4"), "case {i}: {response}");
            let c = ctrl.lock().unwrap();
            assert!(c.acked && !c.force_resync);
            assert_eq!(c.webhook.until, Some(until));
            assert_eq!(c.webhook.agent.as_deref(), Some("codex"));
            assert_eq!(c.webhook.headline.as_deref(), Some("PREVIOUS"));
            assert_eq!(c.webhook.state, Some(AI_STATE_READY));
        }
    }

    #[test]
    fn stalled_body_has_a_total_deadline() {
        let ctrl = Arc::new(Mutex::new(SharedAiControl::default()));
        let start = Instant::now();
        let response = exchange(
            &ctrl,
            b"POST /ai HTTP/1.1\r\nContent-Length: 99\r\n\r\n{",
            false,
        );
        assert!(response.starts_with("HTTP/1.1 408"));
        assert!(start.elapsed() < Duration::from_secs(4));
        assert!(ctrl.lock().unwrap().webhook.state.is_none());
    }

    #[test]
    fn browser_cross_origin_requests_are_blocked_with_403() {
        let ctrl = Arc::new(Mutex::new(SharedAiControl::default()));
        let body = r#"{"state":"attn","headline":"SPOOFED"}"#;
        for hdr in [
            "Origin: https://evil.example",
            "Sec-Fetch-Site: cross-site",
            "sec-fetch-site: same-site",
        ] {
            let req = format!(
                "POST /ai HTTP/1.1\r\n{hdr}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let resp = exchange(&ctrl, req.as_bytes(), true);
            assert!(resp.starts_with("HTTP/1.1 403"), "got {resp}");
            assert!(ctrl.lock().unwrap().webhook.state.is_none());
        }
    }
}
