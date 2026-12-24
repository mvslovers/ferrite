//! A fake SE for the client's tests: connections on duplexes in memory,
//! each served on a thread of its own by a script of the test's.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;
use std::{fmt, io};

use ferrite_http::body::BodyReader;
use ferrite_http::duplex::{End, PipeReader, PipeWriter, duplex};
use ferrite_http::head::{
    Limits, RequestHead, ResponseHead, read_request_head, write_response_head,
};
use ferrite_http::ws::{self, FrameWriter, Message, MessageReader, Opcode, Role, WsError};
use ferrite_se_api::ClientFrame;
use ferrite_se_client::{Connect, Connection};

/// The SE's end of one connection.
pub struct Peer {
    pub reader: BufReader<PipeReader>,
    pub writer: PipeWriter,
    /// Which connection it is, from 1.
    pub number: usize,
}

impl fmt::Debug for Peer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Peer {}", self.number)
    }
}

impl Peer {
    /// The next request with its body, `None` where the client closed.
    pub fn request(&mut self) -> Option<(RequestHead, Vec<u8>)> {
        let head = read_request_head(&mut self.reader, &Limits::DEFAULT).ok()?;
        let framing = head.framing().unwrap();
        let body = BodyReader::new(&mut self.reader, framing, &Limits::DEFAULT)
            .read_whole()
            .unwrap();
        Some((head, body))
    }

    /// The next request's head, its body left unread; `None` where the
    /// client closed.
    pub fn head(&mut self) -> Option<RequestHead> {
        read_request_head(&mut self.reader, &Limits::DEFAULT).ok()
    }

    /// The body of the request whose head is `head`, read through: what
    /// came of it, and whether it came whole.
    pub fn body(&mut self, head: &RequestHead) -> (Vec<u8>, bool) {
        let framing = head.framing().unwrap();
        let mut body = BodyReader::new(&mut self.reader, framing, &Limits::DEFAULT);
        let mut bytes = Vec::new();
        let whole = body.read_to_end(&mut bytes).is_ok();
        (bytes, whole)
    }

    /// Whether the client sends nothing for `wait`.
    pub fn quiet_for(&mut self, wait: Duration) -> bool {
        self.reader.get_mut().set_read_timeout(Some(wait));
        let quiet = matches!(
            self.reader.fill_buf(),
            Err(e) if e.kind() == io::ErrorKind::TimedOut
        );
        self.reader.get_mut().set_read_timeout(None);
        quiet
    }

    /// An answer with a body of `content_type`, by its length.
    pub fn answer(
        &mut self,
        status: u16,
        fields: &[(&str, &str)],
        content_type: &str,
        body: &[u8],
    ) {
        let mut head = ResponseHead::new(status);
        for (n, v) in fields {
            head.headers.add(*n, *v);
        }
        if !body.is_empty() || status >= 200 {
            head.headers.add("Content-Type", content_type);
            head.headers.add("Content-Length", body.len().to_string());
        }
        write_response_head(&mut self.writer, &head).unwrap();
        self.writer.write_all(body).unwrap();
    }

    /// 200 with a JSON body.
    pub fn json(&mut self, body: &str) {
        self.answer(
            200,
            &[("Ferrite-Event-Sequence", "7")],
            "application/json",
            body.as_bytes(),
        );
    }

    /// Raw bytes.
    pub fn raw(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
    }

    /// Answers a WebSocket upgrade with 101: the request's head, `None`
    /// where the client closed.
    pub fn upgrade(&mut self) -> Option<RequestHead> {
        let (head, _) = self.request()?;
        let answer = ws::accept(&head).unwrap();
        write_response_head(&mut self.writer, &answer).unwrap();
        Some(head)
    }

    /// The client's next message, as the SE reads it.
    pub fn message(&mut self) -> Result<Message, WsError> {
        MessageReader::new(Role::Server, &Limits::DEFAULT).read(&mut self.reader)
    }

    /// The client's next message, a client frame in JSON.
    pub fn client_frame(&mut self) -> ClientFrame {
        match self.message().unwrap() {
            Message::Text(text) => serde_json::from_str(&text).unwrap(),
            other => panic!("not a client frame: {other:?}"),
        }
    }

    /// A text frame of the SE's.
    pub fn text(&mut self, text: &str) {
        FrameWriter::new(Role::Server)
            .text(&mut self.writer, text)
            .unwrap();
    }

    /// A frame of the SE's.
    pub fn frame(&mut self, opcode: Opcode, payload: &[u8]) {
        FrameWriter::new(Role::Server)
            .write_frame(&mut self.writer, true, opcode, payload)
            .unwrap();
    }

    /// Whether the client closed the connection: end of file next.
    pub fn closed(&mut self) -> bool {
        self.reader.fill_buf().map(|b| b.is_empty()).unwrap_or(true)
    }
}

/// Connections to the fake SE: each `connect` hands its server end to the
/// script, on a thread of its own.
pub struct Fake {
    ends: Mutex<mpsc::Sender<(End, usize)>>,
    pub connects: Arc<AtomicUsize>,
    pub refuse: AtomicBool,
}

impl Fake {
    /// A fake SE that runs `script` for each connection, on its thread.
    pub fn new(script: impl Fn(Peer) + Send + Sync + 'static) -> Arc<Self> {
        let (tx, rx) = mpsc::channel::<(End, usize)>();
        let script = Arc::new(script);
        thread::spawn(move || {
            for (end, number) in rx {
                let script = script.clone();
                thread::spawn(move || {
                    script(Peer {
                        reader: BufReader::new(end.reader),
                        writer: end.writer,
                        number,
                    })
                });
            }
        });
        Arc::new(Self {
            ends: Mutex::new(tx),
            connects: Arc::new(AtomicUsize::new(0)),
            refuse: AtomicBool::new(false),
        })
    }

    /// The connections opened so far.
    pub fn connects(&self) -> usize {
        self.connects.load(Ordering::SeqCst)
    }
}

impl Connect for Fake {
    fn connect(&self, timeout: Duration) -> io::Result<Connection> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        let number = self.connects.fetch_add(1, Ordering::SeqCst) + 1;
        let (client, server) = duplex(64 << 10);
        let shutdown = client.shutdown_handle();
        let (mut reader, writer) = (client.reader, client.writer);
        reader.set_read_timeout(Some(timeout));
        self.ends
            .lock()
            .unwrap()
            .send((server, number))
            .map_err(|_| io::Error::from(io::ErrorKind::ConnectionRefused))?;
        Ok(Connection {
            reader: Box::new(reader),
            writer: Box::new(writer),
            shutdown: Arc::new(move || shutdown.shutdown()),
        })
    }

    fn host(&self) -> &str {
        "127.0.0.1:9950"
    }
}
