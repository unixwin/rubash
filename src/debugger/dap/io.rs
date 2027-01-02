//! Framed DAP reader bridge, message transport, and stdio capture.

use super::*;

/// One inbound protocol message, as framed and parsed by the
/// reader thread.
pub(super) enum Inbound {
    /// A client request: `(seq, command, arguments)`.
    Request(i64, String, Json),
    /// The stream broke: malformed framing or JSON. No response
    /// is possible (a seq cannot be trusted), so the server
    /// treats this exactly like EOF.
    Broken,
}

/// State shared with the reader thread. The reader thread never
/// touches the session itself; the flag handle is the whole of
/// its access, per the session's cross-thread contract.
pub(super) struct ReaderBridge {
    /// The running session's asynchronous stop flag; `None`
    /// whenever no debuggee is running.
    pub(super) session_flag: Mutex<Option<Arc<AtomicBool>>>,
    /// True while the debuggee runs free (not parked at a stop
    /// the adapter is serving).
    pub(super) running: AtomicBool,
    /// The seq of a `pause` request the reader thread applied
    /// to the stop flag directly; the adapter owes it a
    /// response at the stop that services it.
    pub(super) pause_reply_seq: Mutex<Option<i64>>,
}

impl ReaderBridge {
    pub(super) fn new() -> Arc<ReaderBridge> {
        Arc::new(ReaderBridge {
            session_flag: Mutex::new(None),
            running: AtomicBool::new(false),
            pause_reply_seq: Mutex::new(None),
        })
    }
}

/// Spawn the reader thread: frame messages off `reader`,
/// forward them into the channel the server consumes.
pub(super) fn spawn_reader<R: Read + Send + 'static>(
    reader: R,
    bridge: Arc<ReaderBridge>,
) -> mpsc::Receiver<Inbound> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(reader);
        loop {
            match read_framed(&mut reader) {
                Ok(Some(text)) => match parse_request(&text) {
                    Ok((seq, command, arguments)) => {
                        if command == "pause" && bridge.running.load(Ordering::Acquire) {
                            // A pause during a free run cannot
                            // queue behind the run: apply it to
                            // the session's stop flag (the
                            // boundary poll services it, DE-07)
                            // and remember the response owed.
                            if let Ok(slot) = bridge.session_flag.lock() {
                                if let Some(flag) = slot.as_ref() {
                                    flag.store(true, Ordering::Release);
                                    if let Ok(mut pending) = bridge.pause_reply_seq.lock() {
                                        *pending = Some(seq);
                                    }
                                    continue;
                                }
                            }
                        }
                        if sender
                            .send(Inbound::Request(seq, command, arguments))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = sender.send(Inbound::Broken);
                        return;
                    }
                },
                Ok(None) => return, // clean EOF: dropping the sender says so
                Err(_) => {
                    let _ = sender.send(Inbound::Broken);
                    return;
                }
            }
        }
    });
    receiver
}

/// Read one Content-Length framed body. `Ok(None)` is a clean
/// EOF before any header byte.
fn read_framed(reader: &mut impl std::io::BufRead) -> std::io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return if content_length.is_none() {
                Ok(None)
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "EOF inside DAP headers",
                ))
            };
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("Content-Length") {
                content_length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let Some(length) = content_length else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "DAP frame without Content-Length",
        ));
    };
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    String::from_utf8(body)
        .map(Some)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "DAP body not UTF-8"))
}

/// Parse one framed body into `(seq, command, arguments)`.
fn parse_request(text: &str) -> Result<(i64, String, Json), String> {
    let value = Json::parse(text)?;
    if value.get("type").and_then(Json::as_str) != Some("request") {
        return Err("message is not a request".to_string());
    }
    let seq = value
        .get("seq")
        .and_then(Json::as_i64)
        .ok_or("request without an integer seq")?;
    let command = value
        .get("command")
        .and_then(Json::as_str)
        .ok_or("request without a command")?
        .to_string();
    let arguments = value.get("arguments").cloned().unwrap_or(Json::Null);
    Ok((seq, command, arguments))
}

/// The writing half of the transport: the server thread is the
/// single writer, so protocol sequence numbers are assigned
/// here, in send order.
pub(super) struct Transport<W: Write> {
    out: W,
    seq: i64,
}

impl<W: Write> Transport<W> {
    pub(super) fn new(out: W) -> Transport<W> {
        Transport { out, seq: 0 }
    }

    pub(super) fn send(&mut self, mut message: Json) {
        self.seq += 1;
        if let Json::Object(pairs) = &mut message {
            pairs.insert(0, ("seq".to_string(), Json::Int(self.seq)));
        }
        let body = message.stringify();
        let frame = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
        // A failed write means the client is gone; the server's
        // next read reports EOF and unwinds the session there.
        let _ = self.out.write_all(frame.as_bytes());
        let _ = self.out.flush();
    }

    pub(super) fn response(
        &mut self,
        request_seq: i64,
        command: &str,
        success: bool,
        body: Option<Json>,
    ) {
        let mut pairs = vec![
            ("type", Json::from("response")),
            ("request_seq", Json::Int(request_seq)),
            ("command", Json::from(command)),
            ("success", Json::Bool(success)),
        ];
        if let Some(body) = body {
            pairs.push(("body", body));
        }
        self.send(Json::obj(pairs));
    }

    pub(super) fn error_response(&mut self, request_seq: i64, command: &str, message: &str) {
        let mut pairs = vec![
            ("type", Json::from("response")),
            ("request_seq", Json::Int(request_seq)),
            ("command", Json::from(command)),
            ("success", Json::Bool(false)),
            ("message", Json::from(message)),
        ];
        pairs.push((
            "body",
            Json::obj(vec![(
                "error",
                Json::obj(vec![
                    ("id", Json::Int(1)),
                    ("format", Json::from(message)),
                    ("showUser", Json::Bool(true)),
                ]),
            )]),
        ));
        self.send(Json::obj(pairs));
    }

    pub(super) fn event(&mut self, name: &str, body: Option<Json>) {
        let mut pairs = vec![("type", Json::from("event")), ("event", Json::from(name))];
        if let Some(body) = body {
            pairs.push(("body", body));
        }
        self.send(Json::obj(pairs));
    }
}

// ---------------------------------------------------------------------
// Debuggee output capture
// ---------------------------------------------------------------------

/// Read-back state for the two capture files the debuggee's
/// fd 1/2 are bound to. Offsets make each drain incremental:
/// every byte is reported exactly once, in arrival order per
/// stream.
pub(super) struct OutputCapture {
    stdout: Option<std::fs::File>,
    stderr: Option<std::fs::File>,
    stdout_offset: u64,
    stderr_offset: u64,
    dir: std::path::PathBuf,
}

impl OutputCapture {
    /// The capture directory's three files: `stdin` (created
    /// empty: the debuggee's fd 0 reads EOF), `stdout`,
    /// `stderr`.
    pub(super) fn paths(&self) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        (
            self.dir.join("stdin"),
            self.dir.join("stdout"),
            self.dir.join("stderr"),
        )
    }

    /// Create the capture directory and the empty stdin file,
    /// and open read handles for the two output captures.
    pub(super) fn create() -> Option<OutputCapture> {
        let dir = std::env::temp_dir().join(format!(
            "rubash-dap-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).ok()?;
        let mut capture = OutputCapture {
            stdout: None,
            stderr: None,
            stdout_offset: 0,
            stderr_offset: 0,
            dir,
        };
        let (stdin_path, stdout_path, stderr_path) = capture.paths();
        std::fs::File::create(&stdin_path).ok()?;
        // The write handles are the executor's, opened by the
        // bind; these read handles are the adapter's own.
        capture.stdout = std::fs::File::open(&stdout_path).ok();
        if capture.stdout.is_none() {
            std::fs::File::create(&stdout_path).ok()?;
            capture.stdout = std::fs::File::open(&stdout_path).ok();
        }
        capture.stderr = std::fs::File::open(&stderr_path).ok();
        if capture.stderr.is_none() {
            std::fs::File::create(&stderr_path).ok()?;
            capture.stderr = std::fs::File::open(&stderr_path).ok();
        }
        Some(capture)
    }

    /// Read whatever the debuggee wrote since the last drain,
    /// as `(stream, text)` pairs in stdout-then-stderr order.
    pub(super) fn drain(&mut self) -> Vec<(OutputStream, String)> {
        let mut chunks = Vec::new();
        for (handle, offset, stream) in [
            (
                &mut self.stdout,
                &mut self.stdout_offset,
                OutputStream::Stdout,
            ),
            (
                &mut self.stderr,
                &mut self.stderr_offset,
                OutputStream::Stderr,
            ),
        ] {
            let Some(file) = handle.as_mut() else {
                continue;
            };
            use std::io::{Read, Seek, SeekFrom};
            if file.seek(SeekFrom::Start(*offset)).is_err() {
                continue;
            }
            let mut bytes = Vec::new();
            if file.read_to_end(&mut bytes).is_ok() && !bytes.is_empty() {
                *offset += bytes.len() as u64;
                chunks.push((stream, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
        chunks
    }
}

impl Drop for OutputCapture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
