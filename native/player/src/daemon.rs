//! kick-daemon client: POST /rpc/<method> with a JSON body, and the /events SSE stream. Plain HTTP/1.1
//! over loopback (no TLS, no Origin header: the daemon treats loopback without Origin as the TV app).
//! Nothing here logs request or reply bodies (channel replies carry the playback token).
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum RpcErr {
    /// Not reachable (refused, timeout, reset): the daemon is down or restarting.
    Down(String),
    /// 404: this daemon has no such method (older build).
    NoMethod,
    /// The daemon answered ok:false (Kick error, bad args, not signed in...).
    Fail(String),
}
impl std::fmt::Display for RpcErr {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self { RpcErr::Down(e) => write!(f, "daemon down: {e}"), RpcErr::NoMethod => write!(f, "unknown method"), RpcErr::Fail(e) => write!(f, "{e}") }
    }
}

fn connect(addr: &str, timeout: Duration) -> Result<TcpStream, RpcErr> {
    let sa = addr.to_socket_addrs().map_err(|e| RpcErr::Down(e.to_string()))?.next().ok_or_else(|| RpcErr::Down("bad address".into()))?;
    let s = TcpStream::connect_timeout(&sa, timeout).map_err(|e| RpcErr::Down(e.to_string()))?;
    let _ = s.set_nodelay(true);
    Ok(s)
}

/// Reads an HTTP/1.1 chunked body as a plain stream.
pub struct Chunked<R: BufRead> { r: R, left: usize, done: bool }
impl<R: BufRead> Chunked<R> { pub fn new(r: R) -> Self { Chunked { r, left: 0, done: false } } }
impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.done { return Ok(0); }
        if self.left == 0 {
            let mut line = String::new();
            loop {
                line.clear();
                if self.r.read_line(&mut line)? == 0 { self.done = true; return Ok(0); }
                if !line.trim().is_empty() { break; } // CRLF after the previous chunk
            }
            let n = usize::from_str_radix(line.trim().split(';').next().unwrap_or("0"), 16).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk"))?;
            if n == 0 { self.done = true; return Ok(0); }
            self.left = n;
        }
        let k = buf.len().min(self.left);
        let got = self.r.read(&mut buf[..k])?;
        if got == 0 { self.done = true; }
        self.left -= got;
        Ok(got)
    }
}

/// Status code and headers (lower-cased names) from the head of a response.
fn read_head<R: BufRead>(r: &mut R) -> std::io::Result<(u16, Vec<(String, String)>)> {
    let mut line = String::new();
    r.read_line(&mut line)?;
    let code = line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad status line"))?;
    let mut hs = vec![];
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 { break; }
        let l = line.trim_end();
        if l.is_empty() { break; }
        if let Some((k, v)) = l.split_once(':') { hs.push((k.trim().to_ascii_lowercase(), v.trim().to_string())); }
    }
    Ok((code, hs))
}

pub fn rpc(addr: &str, method: &str, body: &Value, timeout: Duration) -> Result<Value, RpcErr> {
    let mut s = connect(addr, Duration::from_secs(2))?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    let b = body.to_string();
    let req = format!("POST /rpc/{method} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len());
    s.write_all(req.as_bytes()).map_err(|e| RpcErr::Down(e.to_string()))?;
    let mut r = BufReader::new(s);
    let (code, hs) = read_head(&mut r).map_err(|e| RpcErr::Down(e.to_string()))?;
    let chunked = hs.iter().any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));
    let mut raw = vec![];
    let lim = 8 << 20;
    let res = if chunked { Chunked::new(r).take(lim).read_to_end(&mut raw) } else { r.take(lim).read_to_end(&mut raw) };
    res.map_err(|e| RpcErr::Down(format!("read: {e}")))?;
    if code == 404 { return Err(RpcErr::NoMethod); }
    let v: Value = serde_json::from_slice(&raw).map_err(|_| RpcErr::Fail(format!("HTTP {code}: not JSON")))?;
    if v.get("ok") == Some(&Value::Bool(false)) {
        return Err(RpcErr::Fail(v.get("error").and_then(Value::as_str).unwrap_or("daemon error").to_string()));
    }
    Ok(v)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Sse { Hello(Option<u64>), State(Option<u64>), Other }

/// Parse one SSE data payload from /events.
pub fn parse_sse(data: &str) -> Sse {
    let Ok(v) = serde_json::from_str::<Value>(data) else { return Sse::Other };
    let rev = v.get("rev").and_then(Value::as_u64);
    match v.get("event").and_then(Value::as_str) { Some("hello") => Sse::Hello(rev), Some("state") => Sse::State(rev), _ => Sse::Other }
}

/// Follow /events until it ends or on() returns false. Err only if it could not connect.
pub fn events(addr: &str, mut on: impl FnMut(Sse) -> bool) -> Result<(), RpcErr> {
    let mut s = connect(addr, Duration::from_secs(2))?;
    // keepalive every 15 s: 40 s of silence means the daemon is wedged or gone
    let _ = s.set_read_timeout(Some(Duration::from_secs(40)));
    s.write_all(format!("GET /events HTTP/1.1\r\nHost: {addr}\r\nAccept: text/event-stream\r\nCache-Control: no-cache\r\n\r\n").as_bytes()).map_err(|e| RpcErr::Down(e.to_string()))?;
    let mut r = BufReader::new(s);
    let (code, hs) = read_head(&mut r).map_err(|e| RpcErr::Down(e.to_string()))?;
    if code != 200 { return Err(RpcErr::Fail(format!("/events HTTP {code}"))); }
    let chunked = hs.iter().any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));
    let body: Box<dyn Read> = if chunked { Box::new(Chunked::new(r)) } else { Box::new(r) };
    let mut lines = BufReader::new(body);
    let mut line = String::new();
    loop {
        line.clear();
        match lines.read_line(&mut line) { Ok(0) | Err(_) => return Ok(()), Ok(_) => {} }
        if let Some(d) = line.trim_end().strip_prefix("data:") {
            if !on(parse_sse(d.trim_start())) { return Ok(()); }
        }
    }
}

/// Percent-encode for a query value.
pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// GET a path on the daemon (the /img proxy). Body capped at max bytes.
pub fn get(addr: &str, path: &str, max: u64, timeout: Duration) -> Result<(u16, Vec<u8>), RpcErr> {
    let mut s = connect(addr, Duration::from_secs(2))?;
    let _ = s.set_read_timeout(Some(timeout));
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes()).map_err(|e| RpcErr::Down(e.to_string()))?;
    let mut r = BufReader::new(s);
    let (code, hs) = read_head(&mut r).map_err(|e| RpcErr::Down(e.to_string()))?;
    let chunked = hs.iter().any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));
    let mut raw = vec![];
    let res = if chunked { Chunked::new(r).take(max).read_to_end(&mut raw) } else { r.take(max).read_to_end(&mut raw) };
    res.map_err(|e| RpcErr::Down(format!("read: {e}")))?;
    Ok((code, raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn serve_once(resp: String) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = c.read(&mut buf);
            c.write_all(resp.as_bytes()).unwrap();
        });
        addr
    }
    fn chunk(s: &str) -> String { format!("{:x}\r\n{s}\r\n", s.len()) }
    fn plain(code: &str, body: &str) -> String { format!("HTTP/1.1 {code}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()) }

    #[test]
    fn rpc_ok_fail_nomethod_and_down() {
        let a = serve_once(plain("200 OK", r#"{"pong":true,"ok":true,"returnValue":true}"#));
        assert_eq!(rpc(&a, "ping", &serde_json::json!({}), Duration::from_secs(2)).unwrap()["pong"], true);
        let a = serve_once(format!("HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n{}{}0\r\n\r\n", chunk(r#"{"ok":false,"error":"kick "#), chunk(r#"500"}"#)));
        assert_eq!(rpc(&a, "browse", &serde_json::json!({}), Duration::from_secs(2)), Err(RpcErr::Fail("kick 500".into())));
        let a = serve_once(plain("404 Not Found", r#"{"ok":false,"error":"unknown method"}"#));
        assert_eq!(rpc(&a, "channelBatch", &serde_json::json!({}), Duration::from_secs(2)), Err(RpcErr::NoMethod));
        let free = { let l = TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().to_string() };
        assert!(matches!(rpc(&free, "ping", &serde_json::json!({}), Duration::from_secs(1)), Err(RpcErr::Down(_))));
    }

    #[test]
    fn sse_stream_hello_then_state() {
        let a = serve_once(format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n{}{}{}0\r\n\r\n",
            chunk("data: {\"event\":\"hello\",\"rev\":3,\"subscribed\":true}\n\n"), chunk("data: {\"event\":\"state\",\"rev\":4}\n\n"), chunk(":hb\n\n")));
        let mut got = vec![];
        events(&a, |m| { got.push(m); true }).unwrap();
        assert_eq!(got, vec![Sse::Hello(Some(3)), Sse::State(Some(4))]);
        assert_eq!(parse_sse(r#"{"event":"state","rev":null}"#), Sse::State(None));
        assert_eq!(enc("https://a.b/c?d=1&e"), "https%3A%2F%2Fa.b%2Fc%3Fd%3D1%26e");
    }
}
