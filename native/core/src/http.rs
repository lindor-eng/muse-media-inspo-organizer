//! A small web server, for the browser extension and for other Muses on the network. Each connection
//! has its own thread, and all of them end when the server is dropped.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use serde::Serialize;

/// Of the request line and headers together, as in Node.
const MAX_HEAD: usize = 16 * 1024;
const MAX_HEADERS: usize = 100;
const MAX_CONNECTIONS: usize = 128;
/// For the next request, or the next piece of one.
const PATIENCE: Duration = Duration::from_secs(60);

pub struct Request<'a> {
    pub method: String,
    /// The path and query, as sent.
    pub target: String,
    pub from: IpAddr,
    headers: Vec<(String, String)>,
    body: Body<'a>,
    reader: &'a mut BufReader<TcpStream>,
    /// Whether all of the body has been read, so another request can follow.
    finished: bool,
}

#[derive(Clone, Copy)]
enum Body<'a> {
    Length(u64),
    Chunked,
    /// Its sender is waiting to be told to send it.
    Waiting(&'a TcpStream, u64),
}

#[derive(Debug, PartialEq)]
pub enum BodyError {
    TooLarge,
    Lost,
}

type Sending = Box<dyn FnOnce(&mut dyn Write) -> anyhow::Result<()> + Send>;

pub enum Content {
    Whole(Vec<u8>),
    /// Of a length that isn't known yet. Failing part way closes the connection, so it can't be
    /// taken for the whole of it.
    Stream(Sending),
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub content: Content,
}

impl Response {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            content: Content::Whole(Vec::new()),
        }
    }

    pub fn json(status: u16, body: &impl Serialize) -> Self {
        let body = serde_json::to_vec(body).unwrap_or_default();
        Self::new(status)
            .with("content-type", "application/json")
            .holding(Content::Whole(body))
    }

    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub fn holding(mut self, content: Content) -> Self {
        self.content = content;
        self
    }
}

impl Request<'_> {
    /// `name` in lower case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn path(&self) -> &str {
        self.target.split(['?', '#']).next().unwrap_or_default()
    }

    /// What `name` is in the query, decoded.
    pub fn query(&self, name: &str) -> Option<String> {
        let (_, query) = self.target.split_once('?')?;
        let query = query.split('#').next().unwrap_or_default();
        url::form_urlencoded::parse(query.as_bytes())
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.into_owned())
    }

    /// The whole body, if it's no more than `limit`.
    pub fn body(&mut self, limit: u64) -> Result<Vec<u8>, BodyError> {
        let mut whole = Vec::new();
        let length = match self.body {
            Body::Length(length) => Some(length),
            Body::Waiting(mut stream, length) => {
                if length <= limit {
                    stream
                        .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                        .map_err(|_| BodyError::Lost)?;
                }
                Some(length)
            }
            Body::Chunked => None,
        };
        if let Some(length) = length {
            if length > limit {
                return Err(BodyError::TooLarge);
            }
            let read = self.reader.take(length).read_to_end(&mut whole);
            if !read.is_ok_and(|n| n as u64 == length) {
                return Err(BodyError::Lost);
            }
        } else {
            read_chunks(self.reader, &mut whole, limit)?;
        }
        self.finished = true;
        Ok(whole)
    }
}

fn read_chunks(
    from: &mut BufReader<TcpStream>,
    whole: &mut Vec<u8>,
    limit: u64,
) -> Result<(), BodyError> {
    let lost = |_| BodyError::Lost;
    let line = |from: &mut BufReader<TcpStream>| {
        let mut line = Vec::new();
        from.take(1024).read_until(b'\n', &mut line).map_err(lost)?;
        if line.ends_with(b"\r\n") {
            Ok(line)
        } else {
            Err(BodyError::Lost)
        }
    };
    loop {
        let size = line(from)?;
        let Ok(httparse::Status::Complete((_, size))) = httparse::parse_chunk_size(&size) else {
            return Err(BodyError::Lost);
        };
        if size == 0 {
            // Anything it adds after the last piece, to an empty line.
            while line(from)? != b"\r\n" {}
            return Ok(());
        }
        if size > limit - whole.len() as u64 {
            return Err(BodyError::TooLarge);
        }
        if from.take(size).read_to_end(whole).map_err(lost)? as u64 != size {
            return Err(BodyError::Lost);
        }
        if line(from)? != b"\r\n" {
            return Err(BodyError::Lost);
        }
    }
}

type Handler = dyn Fn(&mut Request) -> Response + Send + Sync;

struct Shared {
    handler: Box<Handler>,
    open: Mutex<HashMap<u64, TcpStream>>,
    next: AtomicU64,
    closing: AtomicBool,
}

impl Shared {
    fn open(&self) -> MutexGuard<'_, HashMap<u64, TcpStream>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Server {
    address: SocketAddr,
    shared: Arc<Shared>,
}

impl Server {
    /// Answers on the first of `addresses` that can be had.
    pub fn start(
        addresses: &[SocketAddr],
        handler: impl Fn(&mut Request) -> Response + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Self::on(TcpListener::bind(addresses)?, handler)
    }

    /// Answers on this.
    pub fn on(
        listener: TcpListener,
        handler: impl Fn(&mut Request) -> Response + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let address = listener.local_addr()?;
        let shared = Arc::new(Shared {
            handler: Box::new(handler),
            open: Mutex::default(),
            next: AtomicU64::new(0),
            closing: AtomicBool::new(false),
        });
        let accepting = shared.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                if accepting.closing.load(SeqCst) {
                    return;
                }
                match stream {
                    Ok(stream) => accept(&accepting, stream),
                    // Out of file handles, say.
                    Err(_) => thread::sleep(Duration::from_millis(50)),
                }
            }
        });
        Ok(Self { address, shared })
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.closing.store(true, SeqCst);
        for (_, stream) in self.shared.open().drain() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        // Has it stop waiting for one.
        let own = match self.address {
            SocketAddr::V4(_) => SocketAddr::from(([127, 0, 0, 1], self.address.port())),
            SocketAddr::V6(_) => SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], self.address.port())),
        };
        let _ = TcpStream::connect_timeout(&own, Duration::from_secs(1));
    }
}

fn accept(shared: &Arc<Shared>, stream: TcpStream) {
    let Ok(kept) = stream.try_clone() else { return };
    let id = shared.next.fetch_add(1, SeqCst);
    {
        let mut open = shared.open();
        // Checked while holding what closing empties, so none is missed.
        if shared.closing.load(SeqCst) || open.len() >= MAX_CONNECTIONS {
            return;
        }
        open.insert(id, kept);
    }
    let shared = shared.clone();
    thread::spawn(move || {
        /// Forgotten however its thread ends.
        struct Open<'a>(&'a Shared, u64);
        impl Drop for Open<'_> {
            fn drop(&mut self) {
                if let Some(stream) = self.0.open().remove(&self.1) {
                    let _ = stream.shutdown(Shutdown::Both);
                }
            }
        }
        let _open = Open(&shared, id);
        if let Err(e) = converse(&shared, &stream) {
            log::debug!("a connection ended: {e:#}");
        }
    });
}

/// Answers requests until there are no more.
fn converse(shared: &Shared, stream: &TcpStream) -> anyhow::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    // As an IPv4 address where it is one, whichever way it came.
    let from = stream.peer_addr()?.ip().to_canonical();
    let mut reader = BufReader::new(stream.try_clone()?);
    loop {
        let head = match read_head(&mut reader)? {
            Head::Is(head) => head,
            Head::End => return Ok(()),
            Head::TooLong => return refuse(stream, reader, 431),
        };
        let Some(Parsed {
            method,
            target,
            headers,
            old,
        }) = parse(&head)
        else {
            return refuse(stream, reader, 400);
        };
        let find = |name: &str| {
            let mut found = headers.iter().filter(|(n, _)| n == name);
            (found.next().map(|(_, v)| v.as_str()), found.next())
        };
        let (length, (coding, _)) = (find("content-length"), find("transfer-encoding"));
        let body = match (length, coding) {
            ((None, _), None) => Some(Body::Length(0)),
            ((None, _), Some(coding)) if coding.eq_ignore_ascii_case("chunked") => {
                Some(Body::Chunked)
            }
            // Two lengths, or both kinds, are how requests are smuggled.
            ((Some(length), None), None) if length.bytes().all(|b| b.is_ascii_digit()) => {
                let waits = find("expect")
                    .0
                    .is_some_and(|e| e.eq_ignore_ascii_case("100-continue"));
                length.parse().ok().map(|length| match waits {
                    true => Body::Waiting(stream, length),
                    false => Body::Length(length),
                })
            }
            _ => None,
        };
        let Some(body) = body else {
            return refuse(stream, reader, 400);
        };
        let connection = find("connection").0.unwrap_or_default().to_lowercase();
        let more = if old {
            connection.contains("keep-alive")
        } else {
            !connection.contains("close")
        };
        let only_head = method == "HEAD";
        let mut request = Request {
            method,
            target,
            from,
            headers,
            finished: matches!(body, Body::Length(0)),
            body,
            reader: &mut reader,
        };
        let response = (shared.handler)(&mut request);
        let more = more && request.finished && !shared.closing.load(SeqCst);
        // Without chunks, the end of the connection is the end of it.
        let more = more && !(old && matches!(response.content, Content::Stream(_)));
        write_to(stream, response, more, only_head, old)?;
        if !more {
            return hang_up(stream, reader);
        }
    }
}

enum Head {
    Is(Vec<u8>),
    End,
    TooLong,
}

fn read_head(reader: &mut BufReader<TcpStream>) -> io::Result<Head> {
    let mut head = Vec::new();
    loop {
        let before = head.len();
        let room = (MAX_HEAD - before) as u64;
        reader.take(room).read_until(b'\n', &mut head)?;
        match &head[before..] {
            [] if room == 0 => return Ok(Head::TooLong),
            [] => return Ok(Head::End),
            // Empty lines before a request are let go.
            b"\r\n" | b"\n" if before == 0 => head.clear(),
            b"\r\n" | b"\n" => return Ok(Head::Is(head)),
            _ => {}
        }
    }
}

struct Parsed {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    /// HTTP/1.0.
    old: bool,
}

fn parse(head: &[u8]) -> Option<Parsed> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    if !request.parse(head).ok()?.is_complete() {
        return None;
    }
    Some(Parsed {
        method: request.method?.to_owned(),
        target: request.path?.to_owned(),
        old: request.version? == 0,
        headers: request
            .headers
            .iter()
            .map(|h| {
                let value = String::from_utf8_lossy(h.value).trim().to_owned();
                (h.name.to_ascii_lowercase(), value)
            })
            .collect(),
    })
}

/// For what isn't a request.
fn refuse(stream: &TcpStream, rest: BufReader<TcpStream>, status: u16) -> anyhow::Result<()> {
    write_to(stream, Response::new(status), false, false, false)?;
    hang_up(stream, rest)
}

/// What's still arriving has to be taken, or closing discards the answer too.
fn hang_up(stream: &TcpStream, rest: BufReader<TcpStream>) -> anyhow::Result<()> {
    stream.shutdown(Shutdown::Write)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let _ = io::copy(&mut rest.take(64 * 1024 * 1024), &mut io::sink());
    Ok(())
}

fn write_to(
    mut stream: &TcpStream,
    response: Response,
    more: bool,
    only_head: bool,
    old: bool,
) -> anyhow::Result<()> {
    let status = response.status;
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason(status));
    for (name, value) in &response.headers {
        // A line break would end the header early.
        let value = value.replace(['\r', '\n'], " ");
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !more {
        head.push_str("connection: close\r\n");
    }
    match response.content {
        Content::Whole(body) => {
            if status != 204 {
                head.push_str(&format!("content-length: {}\r\n", body.len()));
            }
            let mut all = head.into_bytes();
            all.extend_from_slice(b"\r\n");
            if !only_head {
                all.extend_from_slice(&body);
            }
            stream.write_all(&all)?;
        }
        Content::Stream(send) => {
            if !old {
                head.push_str("transfer-encoding: chunked\r\n");
            }
            head.push_str("\r\n");
            stream.write_all(head.as_bytes())?;
            if only_head {
                return Ok(());
            }
            if old {
                return send(&mut stream);
            }
            send(&mut Chunks(stream))?;
            stream.write_all(b"0\r\n\r\n")?;
        }
    }
    Ok(())
}

struct Chunks<'a>(&'a TcpStream);

impl Write for Chunks<'_> {
    fn write(&mut self, piece: &[u8]) -> io::Result<usize> {
        if !piece.is_empty() {
            let mut chunk = format!("{:x}\r\n", piece.len()).into_bytes();
            chunk.extend_from_slice(piece);
            chunk.extend_from_slice(b"\r\n");
            self.0.write_all(&chunk)?;
        }
        Ok(piece.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serve() -> Server {
        let here = SocketAddr::from(([127, 0, 0, 1], 0));
        Server::start(&[here], |request| match request.path() {
            "/echo" => match request.body(10) {
                Ok(body) => Response::new(200).holding(Content::Whole(body)),
                Err(BodyError::TooLarge) => Response::new(413),
                Err(BodyError::Lost) => Response::new(400),
            },
            "/stream" => Response::new(200).holding(Content::Stream(Box::new(|to| {
                to.write_all(b"one ")?;
                to.write_all(b"two")?;
                Ok(())
            }))),
            "/half" => Response::new(200).holding(Content::Stream(Box::new(|to| {
                to.write_all(b"one ")?;
                anyhow::bail!("lost it")
            }))),
            _ => Response::json(404, &request.query("name")),
        })
        .unwrap()
    }

    /// All that's said back to `said` before the connection ends.
    fn say(server: &Server, said: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(said.as_bytes()).unwrap();
        let mut back = Vec::new();
        stream.read_to_end(&mut back).unwrap();
        String::from_utf8(back).unwrap()
    }

    const LAST: &str = "GET /?name=a%20b+c HTTP/1.1\r\nConnection: close\r\n\r\n";

    #[test]
    fn requests_follow_each_other() {
        let server = serve();
        let back = say(
            &server,
            &format!(
                "POST /echo HTTP/1.1\r\nContent-Length: 3\r\n\r\nabcPOST /echo HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nde\r\n1;x=y\r\nf\r\n0\r\n\r\nGET /stream HTTP/1.1\r\n\r\n{LAST}"
            ),
        );
        let bodies: Vec<_> = back
            .split("HTTP/1.1 ")
            .skip(1)
            .map(|r| r.split_once("\r\n\r\n").unwrap().1)
            .collect();
        assert_eq!(
            bodies,
            [
                "abc",
                "def",
                "4\r\none \r\n3\r\ntwo\r\n0\r\n\r\n",
                "\"a b c\""
            ]
        );
    }

    #[test]
    fn bad_requests_are_refused() {
        let server = serve();
        let status = |said: &str| say(&server, said)[9..12].to_owned();
        assert_eq!(status("nonsense\r\n\r\n"), "400");
        assert_eq!(
            status("POST /echo HTTP/1.1\r\nContent-Length: 11\r\n\r\nabcdefghijk"),
            "413"
        );
        let chunks = "POST /echo HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert_eq!(
            status(&format!("{chunks}b\r\nabcdefghijk\r\n0\r\n\r\n")),
            "413"
        );
        assert_eq!(status(&format!("{chunks}ffffffffffffffff\r\n")), "413");
        assert_eq!(status(&format!("{chunks}2\r\nabc\r\n")), "400");
        let both = "POST /echo HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert_eq!(status(both), "400");
        let two = "POST /echo HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n";
        assert_eq!(status(two), "400");
        let long = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "x".repeat(MAX_HEAD));
        assert_eq!(status(&long), "431");
    }

    #[test]
    fn what_is_cut_short_shows() {
        let back = say(&serve(), "GET /half HTTP/1.1\r\n\r\n");
        assert!(back.ends_with("4\r\none \r\n"), "{back}");
    }

    #[test]
    fn dropping_it_ends_everything() {
        let server = serve();
        let port = server.port();
        let mut waiting = TcpStream::connect(("127.0.0.1", port)).unwrap();
        waiting.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        assert!(waiting.read(&mut [0; 1000]).unwrap() > 0);
        drop(server);
        waiting
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(waiting.read(&mut [0; 10]).unwrap(), 0);
        // The listener goes when its thread does, a moment later.
        for _ in 0..100 {
            if TcpStream::connect(("127.0.0.1", port)).is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("still listening");
    }
}
