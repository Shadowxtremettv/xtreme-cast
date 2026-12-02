//! A small RTMP / RTMPS publisher (what OBS speaks to Twitch, Kick and YouTube), for the phone app, which has
//! no FFmpeg: handshake, connect, createStream, publish, then FLV audio/video messages in chunks.
//! Also the FLV payloads for H.264 and AAC (sequence headers and frames) and a per-destination sender that
//! keeps going when the network is slow (drops video until the next key frame rather than falling behind).
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---- Address ----

#[derive(Clone, PartialEq, Debug)]
pub struct Url { pub tls: bool, pub host: String, pub port: u16, pub app: String, pub stream: String, pub tc_url: String }

/// "rtmp(s)://host[:port]/app/streamkey[?query]" → parts. The key is everything after the app.
pub fn parse_url(u: &str) -> Result<Url, String> {
    let (tls, rest) = if let Some(r) = u.strip_prefix("rtmps://") { (true, r) } else if let Some(r) = u.strip_prefix("rtmp://") { (false, r) } else { return Err("The server should start with rtmp:// or rtmps://".into()) };
    let (hostport, path) = rest.split_once('/').ok_or("The address has no app name")?;
    let (host, port) = match hostport.rsplit_once(':') { Some((h, p)) => (h.to_string(), p.parse().map_err(|_| "Bad port in the address")?), None => (hostport.to_string(), if tls { 443 } else { 1935 }) };
    let (app, stream) = path.split_once('/').ok_or("The address has no stream key")?;
    if host.is_empty() || app.is_empty() || stream.is_empty() { return Err("The address is incomplete".into()); }
    Ok(Url { tls, tc_url: format!("{}://{}/{}", if tls { "rtmps" } else { "rtmp" }, hostport, app), host, port, app: app.to_string(), stream: stream.to_string() })
}

// ---- AMF0 (just what RTMP commands need) ----

#[derive(Clone, PartialEq, Debug)]
pub enum Amf { Num(f64), Bool(bool), Str(String), Obj(Vec<(String, Amf)>), Null }

fn amf_write(out: &mut Vec<u8>, v: &Amf) {
    match v {
        Amf::Num(n) => { out.push(0); out.extend_from_slice(&n.to_be_bytes()); }
        Amf::Bool(b) => { out.push(1); out.push(*b as u8); }
        Amf::Str(s) => { out.push(2); out.extend_from_slice(&(s.len() as u16).to_be_bytes()); out.extend_from_slice(s.as_bytes()); }
        Amf::Obj(kv) => { out.push(3); for (k, v) in kv { out.extend_from_slice(&(k.len() as u16).to_be_bytes()); out.extend_from_slice(k.as_bytes()); amf_write(out, v); } out.extend_from_slice(&[0, 0, 9]); }
        Amf::Null => out.push(5),
    }
}

fn amf_read(b: &[u8], p: &mut usize) -> Option<Amf> {
    let t = *b.get(*p)?; *p += 1;
    let str16 = |b: &[u8], p: &mut usize| -> Option<String> { let n = u16::from_be_bytes([*b.get(*p)?, *b.get(*p + 1)?]) as usize; *p += 2; let s = String::from_utf8_lossy(b.get(*p..*p + n)?).to_string(); *p += n; Some(s) };
    Some(match t {
        0 => { let v = f64::from_be_bytes(b.get(*p..*p + 8)?.try_into().ok()?); *p += 8; Amf::Num(v) }
        1 => { let v = *b.get(*p)? != 0; *p += 1; Amf::Bool(v) }
        2 => Amf::Str(str16(b, p)?),
        3 | 8 => {
            if t == 8 { *p += 4; }
            let mut kv = vec![];
            loop {
                if b.get(*p..*p + 3)? == [0, 0, 9] { *p += 3; break; }
                let k = str16(b, p)?;
                kv.push((k, amf_read(b, p)?));
            }
            Amf::Obj(kv)
        }
        5 | 6 => Amf::Null,
        _ => return None,
    })
}

fn amf_all(b: &[u8]) -> Vec<Amf> { let mut p = 0; let mut v = vec![]; while p < b.len() { match amf_read(b, &mut p) { Some(x) => v.push(x), None => break } } v }

fn field<'a>(o: &'a Amf, k: &str) -> Option<&'a Amf> { if let Amf::Obj(kv) = o { kv.iter().find(|(x, _)| x == k).map(|(_, v)| v) } else { None } }

// ---- Connection ----

trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

/// One publishing connection.
pub struct Conn {
    io: Box<dyn Io>,
    tcp: TcpStream,
    out_chunk: usize,
    in_chunk: usize,
    stream_id: u32,
    inbuf: Vec<u8>,
    // Incoming chunk streams: (timestamp, length, type, stream id, payload so far).
    chunks: HashMap<u32, (u32, usize, u8, u32, Vec<u8>)>,
    received: u64, acked: u64, ack_window: u64,
    since_poll: u32,
}

const CS_CONTROL: u32 = 2;
const CS_COMMAND: u32 = 3;
const CS_AUDIO: u32 = 4;
const CS_VIDEO: u32 = 6;

impl Conn {
    /// Connects and starts publishing (handshake, connect, createStream, publish). Blocking, up to ~10 s.
    pub fn publish(url: &str) -> Result<Conn, String> {
        let u = parse_url(url)?;
        use std::net::ToSocketAddrs;
        let addr = (u.host.as_str(), u.port).to_socket_addrs().map_err(|_| format!("Couldn't find {}", u.host))?.next().ok_or_else(|| format!("Couldn't find {}", u.host))?;
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(8)).map_err(|e| format!("Couldn't connect to {}: {e}", u.host))?;
        let _ = tcp.set_nodelay(true);
        tcp.set_read_timeout(Some(Duration::from_secs(10))).ok();
        tcp.set_write_timeout(Some(Duration::from_secs(10))).ok();
        let io: Box<dyn Io> = if u.tls {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions().map_err(|e| e.to_string())?
                .with_root_certificates(roots).with_no_client_auth();
            let name = rustls::pki_types::ServerName::try_from(u.host.clone()).map_err(|_| "Bad server name".to_string())?;
            let conn = rustls::ClientConnection::new(Arc::new(cfg), name).map_err(|e| e.to_string())?;
            Box::new(rustls::StreamOwned::new(conn, tcp.try_clone().map_err(|e| e.to_string())?))
        } else { Box::new(tcp.try_clone().map_err(|e| e.to_string())?) };
        let mut c = Conn { io, tcp, out_chunk: 128, in_chunk: 128, stream_id: 0, inbuf: vec![], chunks: HashMap::new(), received: 0, acked: 0, ack_window: 2_500_000, since_poll: 0 };
        c.handshake().map_err(|e| format!("The server didn't answer (handshake: {e})"))?;
        // Bigger chunks: fewer headers.
        c.send_msg(CS_CONTROL, 1, 0, 0, &4096u32.to_be_bytes()).map_err(|e| e.to_string())?;
        c.out_chunk = 4096;
        c.command("connect", 1.0, vec![Amf::Obj(vec![
            ("app".into(), Amf::Str(u.app.clone())), ("type".into(), Amf::Str("nonprivate".into())),
            ("flashVer".into(), Amf::Str("FMLE/3.0 (compatible; FMSc/1.0)".into())), ("tcUrl".into(), Amf::Str(u.tc_url.clone())),
        ])], 0).map_err(|e| e.to_string())?;
        c.wait_result(1.0)?;
        c.command("releaseStream", 2.0, vec![Amf::Null, Amf::Str(u.stream.clone())], 0).map_err(|e| e.to_string())?;
        c.command("FCPublish", 3.0, vec![Amf::Null, Amf::Str(u.stream.clone())], 0).map_err(|e| e.to_string())?;
        c.command("createStream", 4.0, vec![Amf::Null], 0).map_err(|e| e.to_string())?;
        let r = c.wait_result(4.0)?;
        c.stream_id = r.iter().rev().find_map(|a| if let Amf::Num(n) = a { Some(*n as u32) } else { None }).unwrap_or(1);
        c.command("publish", 5.0, vec![Amf::Null, Amf::Str(u.stream.clone()), Amf::Str("live".into())], c.stream_id).map_err(|e| e.to_string())?;
        c.wait_publish()?;
        // From now on: never block on reading (the server rarely says anything while we publish).
        c.tcp.set_read_timeout(Some(Duration::from_millis(1))).ok();
        Ok(c)
    }

    fn handshake(&mut self) -> std::io::Result<()> {
        let mut c1 = vec![0u8; 1537];
        c1[0] = 3;
        for (i, b) in c1[9..].iter_mut().enumerate() { *b = (i as u32).wrapping_mul(2_654_435_761).to_be_bytes()[0]; }
        self.io.write_all(&c1)?;
        self.io.flush()?;
        let mut s = vec![0u8; 1 + 1536 + 1536];
        self.io.read_exact(&mut s)?;
        self.io.write_all(&s[1..1537])?;   // C2 = S1
        self.io.flush()
    }

    fn command(&mut self, name: &str, txn: f64, args: Vec<Amf>, sid: u32) -> std::io::Result<()> {
        let mut b = vec![];
        amf_write(&mut b, &Amf::Str(name.into()));
        amf_write(&mut b, &Amf::Num(txn));
        for a in &args { amf_write(&mut b, a); }
        self.send_msg(CS_COMMAND, 20, 0, sid, &b)
    }

    /// One message in chunks (type-0 header first, type-3 for the rest).
    fn send_msg(&mut self, csid: u32, kind: u8, ts: u32, sid: u32, data: &[u8]) -> std::io::Result<()> {
        let ext = ts >= 0xff_ffff;
        let mut out = Vec::with_capacity(data.len() + 32);
        out.push(csid as u8);
        let t = if ext { 0xff_ffff } else { ts };
        out.extend_from_slice(&t.to_be_bytes()[1..]);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
        out.push(kind);
        out.extend_from_slice(&sid.to_le_bytes());
        if ext { out.extend_from_slice(&ts.to_be_bytes()); }
        for (i, piece) in data.chunks(self.out_chunk.max(1)).enumerate() {
            if i > 0 { out.push(0xc0 | csid as u8); if ext { out.extend_from_slice(&ts.to_be_bytes()); } }
            out.extend_from_slice(piece);
        }
        if data.is_empty() { /* header only */ }
        self.io.write_all(&out)?;
        self.io.flush()
    }

    /// Reads whatever has arrived (blocking up to the socket's read timeout) and returns complete messages.
    fn pump(&mut self) -> std::io::Result<Vec<(u8, u32, Vec<u8>)>> {
        let mut buf = [0u8; 16384];
        match self.io.read(&mut buf) {
            Ok(0) => return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the server closed the connection")),
            Ok(n) => { self.inbuf.extend_from_slice(&buf[..n]); self.received += n as u64; }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e),
        }
        let mut out = vec![];
        while let Some(m) = self.parse_chunk() { if let Some(m) = m { out.push(m); } }
        for (kind, _, data) in &out {
            match kind {
                1 if data.len() >= 4 => self.in_chunk = (u32::from_be_bytes([data[0], data[1], data[2], data[3]]) & 0x7fff_ffff).max(1) as usize,
                5 if data.len() >= 4 => self.ack_window = u32::from_be_bytes([data[0], data[1], data[2], data[3]]).max(1) as u64,
                // Ping request → ping response.
                4 if data.len() >= 6 && data[0] == 0 && data[1] == 6 => { let mut r = vec![0u8, 7]; r.extend_from_slice(&data[2..6]); self.send_msg(CS_CONTROL, 4, 0, 0, &r)?; }
                _ => {}
            }
        }
        if self.received - self.acked >= self.ack_window / 2 { self.acked = self.received; self.send_msg(CS_CONTROL, 3, 0, 0, &(self.received as u32).to_be_bytes())?; }
        Ok(out)
    }

    /// One chunk from the input buffer: None = not enough data yet; Some(None) = a chunk, message not complete.
    fn parse_chunk(&mut self) -> Option<Option<(u8, u32, Vec<u8>)>> {
        let b = &self.inbuf;
        let b0 = *b.first()?;
        let fmt = b0 >> 6;
        let (csid, mut p) = match b0 & 0x3f { 0 => (*b.get(1)? as u32 + 64, 2), 1 => (*b.get(1)? as u32 + 64 + (*b.get(2)? as u32) * 256, 3), x => (x as u32, 1) };
        let prev = self.chunks.get(&csid).cloned().unwrap_or((0, 0, 0, 0, vec![]));
        let (mut ts, mut len, mut kind, mut sid) = (prev.0, prev.1, prev.2, prev.3);
        let u24 = |b: &[u8], i: usize| -> Option<u32> { Some(((*b.get(i)? as u32) << 16) | ((*b.get(i + 1)? as u32) << 8) | *b.get(i + 2)? as u32) };
        let mut tsf = None;
        match fmt {
            0 => { tsf = Some(u24(b, p)?); len = u24(b, p + 3)? as usize; kind = *b.get(p + 6)?; sid = u32::from_le_bytes(b.get(p + 7..p + 11)?.try_into().ok()?); p += 11; }
            1 => { tsf = Some(u24(b, p)?); len = u24(b, p + 3)? as usize; kind = *b.get(p + 6)?; p += 7; }
            2 => { tsf = Some(u24(b, p)?); p += 3; }
            _ => {}
        }
        if tsf == Some(0xff_ffff) { let e = u32::from_be_bytes(b.get(p..p + 4)?.try_into().ok()?); p += 4; ts = e; } else if let Some(t) = tsf { ts = if fmt == 0 { t } else { ts.wrapping_add(t) }; }
        let have = if fmt == 3 { prev.4.len() } else { 0 };
        let take = (len.saturating_sub(have)).min(self.in_chunk);
        let piece = b.get(p..p + take)?.to_vec();
        self.inbuf.drain(..p + take);
        let mut payload = if fmt == 3 { prev.4 } else { vec![] };
        payload.extend(piece);
        if payload.len() >= len {
            self.chunks.insert(csid, (ts, len, kind, sid, vec![]));
            Some(Some((kind, sid, payload)))
        } else {
            self.chunks.insert(csid, (ts, len, kind, sid, payload));
            Some(None)
        }
    }

    fn wait_result(&mut self, txn: f64) -> Result<Vec<Amf>, String> {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            for (kind, _, data) in self.pump().map_err(|e| format!("The server closed the connection ({e})"))? {
                if kind != 20 { continue; }
                let v = amf_all(&data);
                match (v.first(), v.get(1)) {
                    (Some(Amf::Str(n)), Some(Amf::Num(t))) if *t == txn && n == "_result" => return Ok(v),
                    (Some(Amf::Str(n)), Some(Amf::Num(t))) if *t == txn && n == "_error" => {
                        let why = v.iter().find_map(|a| field(a, "description").and_then(|d| if let Amf::Str(s) = d { Some(s.clone()) } else { None })).unwrap_or_default();
                        return Err(format!("The server refused the connection. {why}"));
                    }
                    _ => {}
                }
            }
        }
        Err("The server didn't answer in time.".into())
    }

    fn wait_publish(&mut self) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            for (kind, _, data) in self.pump().map_err(|_| "The server closed the connection (usually a wrong or expired stream key).".to_string())? {
                if kind != 20 { continue; }
                let v = amf_all(&data);
                if !matches!(v.first(), Some(Amf::Str(n)) if n == "onStatus") { continue; }
                let code = v.iter().find_map(|a| field(a, "code").and_then(|d| if let Amf::Str(s) = d { Some(s.clone()) } else { None })).unwrap_or_default();
                if code == "NetStream.Publish.Start" { return Ok(()); }
                if code.contains("BadName") || code.contains("Failed") || code.contains("Rejected") || code.contains("Error") { return Err("The platform didn't accept the stream key.".into()); }
            }
        }
        // Some servers never confirm; carry on (a wrong key closes the connection soon after).
        Ok(())
    }

    /// Stream info for the player (onMetaData).
    pub fn send_meta(&mut self, width: u32, height: u32, fps: f64, video_kbps: u32, audio_kbps: u32, sample_rate: u32, channels: u32) -> std::io::Result<()> {
        let mut b = vec![];
        amf_write(&mut b, &Amf::Str("@setDataFrame".into()));
        amf_write(&mut b, &Amf::Str("onMetaData".into()));
        amf_write(&mut b, &Amf::Obj(vec![
            ("width".into(), Amf::Num(width as f64)), ("height".into(), Amf::Num(height as f64)), ("framerate".into(), Amf::Num(fps)),
            ("videocodecid".into(), Amf::Num(7.0)), ("videodatarate".into(), Amf::Num(video_kbps as f64)),
            ("audiocodecid".into(), Amf::Num(10.0)), ("audiodatarate".into(), Amf::Num(audio_kbps as f64)),
            ("audiosamplerate".into(), Amf::Num(sample_rate as f64)), ("audiosamplesize".into(), Amf::Num(16.0)), ("stereo".into(), Amf::Bool(channels > 1)),
            ("encoder".into(), Amf::Str("Xtreme Cast".into())),
        ]));
        self.send_msg(CS_COMMAND, 18, 0, self.stream_id, &b)
    }

    /// An FLV audio (8) or video (9) message.
    pub fn send(&mut self, kind: u8, ts_ms: u32, data: &[u8]) -> std::io::Result<()> {
        self.send_msg(if kind == 8 { CS_AUDIO } else { CS_VIDEO }, kind, ts_ms, self.stream_id, data)?;
        // Now and then: read what the server said (acknowledgements, pings, a goodbye).
        self.since_poll += 1;
        if self.since_poll >= 30 { self.since_poll = 0; self.pump()?; }
        Ok(())
    }

    /// Ends the stream politely.
    pub fn close(mut self) {
        let sid = self.stream_id;
        let _ = self.command("FCUnpublish", 6.0, vec![Amf::Null], 0);
        let _ = self.command("deleteStream", 7.0, vec![Amf::Null, Amf::Num(sid as f64)], 0);
        let _ = self.tcp.shutdown(std::net::Shutdown::Both);
    }
}

// ---- FLV payloads ----

/// Splits Annex B data (00 00 01 / 00 00 00 01 start codes) into NAL units.
pub fn annexb_nals(b: &[u8]) -> Vec<&[u8]> {
    let mut starts = vec![];
    let mut i = 0;
    while i + 3 <= b.len() {
        if b[i] == 0 && b[i + 1] == 0 && b[i + 2] == 1 { starts.push(i + 3); i += 3; } else { i += 1; }
    }
    let mut out = vec![];
    for (k, s) in starts.iter().enumerate() {
        let mut e = if k + 1 < starts.len() { starts[k + 1] - 3 } else { b.len() };
        while e > *s && b[e - 1] == 0 { e -= 1; }   // trailing zero of a 4-byte start code
        if e > *s { out.push(&b[*s..e]); }
    }
    out
}

/// H.264 sequence header (AVCDecoderConfigurationRecord) from SPS and PPS.
pub fn avc_seq_header(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut v = vec![0x17, 0x00, 0, 0, 0, 1, *sps.get(1).unwrap_or(&100), *sps.get(2).unwrap_or(&0), *sps.get(3).unwrap_or(&40), 0xff, 0xe1];
    v.extend_from_slice(&(sps.len() as u16).to_be_bytes()); v.extend_from_slice(sps);
    v.push(1); v.extend_from_slice(&(pps.len() as u16).to_be_bytes()); v.extend_from_slice(pps);
    v
}

/// An H.264 frame (NAL units, without SPS/PPS/AUD) as an FLV video payload.
pub fn avc_frame(nals: &[&[u8]], key: bool, cts_ms: i32) -> Vec<u8> {
    let mut v = vec![if key { 0x17 } else { 0x27 }, 0x01];
    v.extend_from_slice(&cts_ms.to_be_bytes()[1..]);
    for n in nals {
        let t = n.first().map(|b| b & 0x1f).unwrap_or(0);
        if matches!(t, 7 | 8 | 9) { continue; }
        v.extend_from_slice(&(n.len() as u32).to_be_bytes());
        v.extend_from_slice(n);
    }
    v
}

/// AAC sequence header (AudioSpecificConfig) and frames.
pub fn aac_seq_header(asc: &[u8]) -> Vec<u8> { let mut v = vec![0xaf, 0x00]; v.extend_from_slice(asc); v }
pub fn aac_frame(raw: &[u8]) -> Vec<u8> { let mut v = vec![0xaf, 0x01]; v.extend_from_slice(raw); v }
/// AudioSpecificConfig for AAC-LC.
pub fn aac_asc(sample_rate: u32, channels: u8) -> [u8; 2] {
    let idx = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000].iter().position(|r| *r == sample_rate).unwrap_or(3) as u8;
    [(2 << 3) | (idx >> 1), ((idx & 1) << 7) | (channels << 3)]
}

// ---- Sending to several platforms ----

#[derive(Clone)]
pub struct Packet { pub kind: u8, pub ts: u32, pub key: bool, pub data: Arc<Vec<u8>> }

#[derive(Clone, PartialEq, Debug)]
pub enum DestState { Connecting, Live, Error(String) }

/// Headers every new connection needs first (metadata values, video and audio sequence headers).
#[derive(Clone, Default)]
pub struct Headers { pub video: Option<Arc<Vec<u8>>>, pub audio: Option<Arc<Vec<u8>>>, pub meta: (u32, u32, f64, u32, u32, u32, u32) }

/// One platform: its own thread and queue. Reconnects if the connection drops (up to 10 times).
pub struct Dest { tx: SyncSender<Packet>, pub state: Arc<Mutex<DestState>>, stop: Arc<std::sync::atomic::AtomicBool>, waiting_key: bool }

impl Dest {
    pub fn start(url: String, headers: Arc<Mutex<Headers>>) -> Dest {
        let (tx, rx) = sync_channel::<Packet>(600);
        let state = Arc::new(Mutex::new(DestState::Connecting));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        { let (state, stop) = (state.clone(), stop.clone()); let _ = std::thread::Builder::new().name("rtmp-send".into()).spawn(move || send_loop(url, headers, rx, state, stop)); }
        Dest { tx, state, stop, waiting_key: false }
    }
    /// Queues a packet. If the network can't keep up, video is skipped until the next key frame.
    pub fn push(&mut self, p: Packet) {
        if p.kind == 9 && self.waiting_key { if !p.key { return; } self.waiting_key = false; }
        match self.tx.try_send(p) {
            Ok(()) => {}
            Err(TrySendError::Full(p)) => { if p.kind == 9 { self.waiting_key = true; } }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
    pub fn stop(&self) { self.stop.store(true, std::sync::atomic::Ordering::Relaxed); }
}

fn send_loop(url: String, headers: Arc<Mutex<Headers>>, rx: Receiver<Packet>, state: Arc<Mutex<DestState>>, stop: Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::atomic::Ordering;
    let set = |s: DestState| *state.lock().unwrap_or_else(|e| e.into_inner()) = s;
    let mut tries = 0;
    while !stop.load(Ordering::Relaxed) {
        set(DestState::Connecting);
        let mut c = match Conn::publish(&url) {
            Ok(c) => c,
            Err(e) => { tries += 1; if tries >= 10 { set(DestState::Error(e)); return; } set(DestState::Error(e)); std::thread::sleep(Duration::from_secs(2)); continue; }
        };
        // Headers, then wait for a key frame so the player starts cleanly.
        let h = headers.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let (w, hh, fps, vk, ak, sr, ch) = h.meta;
        if c.send_meta(w, hh, fps, vk, ak, sr, ch).is_err() { continue; }
        if let Some(v) = &h.video { if c.send(9, 0, v).is_err() { continue; } }
        if let Some(a) = &h.audio { if c.send(8, 0, a).is_err() { continue; } }
        set(DestState::Live);
        tries = 0;
        let mut started = false;
        let mut failed = false;
        while !stop.load(Ordering::Relaxed) {
            let p = match rx.recv_timeout(Duration::from_millis(500)) { Ok(p) => p, Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue, Err(_) => { failed = false; break; } };
            if p.kind == 9 && !started { if !p.key { continue; } started = true; }
            if c.send(p.kind, p.ts, &p.data).is_err() { failed = true; break; }
        }
        if !failed { c.close(); return; }
        set(DestState::Error("The connection dropped; reconnecting…".into()));
        std::thread::sleep(Duration::from_secs(1));
    }
}
