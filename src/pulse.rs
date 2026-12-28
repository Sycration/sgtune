//! Audio output through a PulseAudio server, for systems on which cpal cannot be used, such as
//! Termux. PipeWire has the same interface.
//!
//! The native protocol is spoken directly over a socket, so no library and no headers are needed.
//! A message is a descriptor of five big-endian numbers (length, channel, offset, flags) with a
//! body. On the channel [`CONTROL`] the body is a command, a list of [`Value`]s that each start
//! with a tag; on others it is audio. Audio is only sent when it is requested by the server.

use crate::audio::flush_denormals;
use crate::engine::{Engine, Link, Shared, pair};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

/// The version of the protocol. Newer ones only have additions that are not needed here.
const VERSION: u32 = 15;
const CONTROL: u32 = u32::MAX;
const NONE: u32 = u32::MAX;
const FLOAT32LE: u8 = 5;
/// Stereo, 32-bit float.
const FRAME: usize = 8;
const FULL_VOLUME: u32 = 0x10000;
const TIMEOUT: Duration = Duration::from_secs(3);
/// The buffer is not made longer than this after dropouts.
const LONGEST: f32 = 0.3;

mod cmd {
    pub const ERROR: u32 = 0;
    pub const REPLY: u32 = 2;
    pub const CREATE_PLAYBACK_STREAM: u32 = 3;
    pub const AUTH: u32 = 8;
    pub const SET_CLIENT_NAME: u32 = 9;
    pub const GET_PLAYBACK_LATENCY: u32 = 14;
    pub const GET_SERVER_INFO: u32 = 20;
    pub const GET_SINK_INFO_LIST: u32 = 22;
    pub const REQUEST: u32 = 61;
    pub const UNDERFLOW: u32 = 63;
    pub const PLAYBACK_STREAM_KILLED: u32 = 64;
    pub const SET_PLAYBACK_STREAM_BUFFER_ATTR: u32 = 72;
}

// ---- Connection ----

enum Socket {
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Socket {
    fn set_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        match self {
            Socket::Unix(s) => s.set_read_timeout(t).and(s.set_write_timeout(t)),
            Socket::Tcp(s) => s.set_read_timeout(t).and(s.set_write_timeout(t)),
        }
    }
    fn try_clone(&self) -> io::Result<Socket> {
        Ok(match self {
            Socket::Unix(s) => Socket::Unix(s.try_clone()?),
            Socket::Tcp(s) => Socket::Tcp(s.try_clone()?),
        })
    }
    fn read_exact(&mut self, b: &mut [u8]) -> io::Result<()> {
        match self {
            Socket::Unix(s) => s.read_exact(b),
            Socket::Tcp(s) => s.read_exact(b),
        }
    }
    fn write_all(&mut self, b: &[u8]) -> io::Result<()> {
        match self {
            Socket::Unix(s) => s.write_all(b),
            Socket::Tcp(s) => s.write_all(b),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Address {
    Unix(PathBuf),
    Tcp(String, u16),
}

impl Address {
    fn connect(&self) -> io::Result<Socket> {
        match self {
            Address::Unix(p) => UnixStream::connect(p).map(Socket::Unix),
            Address::Tcp(host, port) => {
                let mut last = io::Error::from(io::ErrorKind::NotFound);
                for a in (host.as_str(), *port).to_socket_addrs()? {
                    match TcpStream::connect_timeout(&a, TIMEOUT) {
                        Ok(s) => {
                            s.set_nodelay(true)?;
                            return Ok(Socket::Tcp(s));
                        }
                        Err(e) => last = e,
                    }
                }
                Err(last)
            }
        }
    }
}

/// Reads the form of `PULSE_SERVER`: addresses with spaces between them, which are tried in order.
fn addresses(list: &str) -> Vec<Address> {
    let one = |s: &str| {
        // A machine id in braces can come first.
        let s = s.strip_prefix('{').and_then(|s| s.split_once('}')).map_or(s, |(_, s)| s);
        if let Some(p) = s.strip_prefix("unix:").or(s.starts_with('/').then_some(s)) {
            return Address::Unix(p.into());
        }
        let s = ["tcp:", "tcp4:", "tcp6:"].iter().find_map(|p| s.strip_prefix(p)).unwrap_or(s);
        let (host, port) = match s.strip_prefix('[').and_then(|s| s.split_once(']')) {
            Some((host, rest)) => (host, rest.strip_prefix(':')),
            None => s.split_once(':').map_or((s, None), |(h, p)| (h, Some(p))),
        };
        Address::Tcp(host.into(), port.and_then(|p| p.parse().ok()).unwrap_or(4713))
    };
    list.split_whitespace().map(one).collect()
}

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The places where the socket of a local server can be.
fn local() -> Vec<Address> {
    let mut dirs = vec![];
    dirs.extend(var("PULSE_RUNTIME_PATH"));
    dirs.extend(var("XDG_RUNTIME_DIR").map(|d| d.join("pulse")));
    // Without a runtime directory, as in Termux, there is a link with the name of the machine.
    let config = var("XDG_CONFIG_HOME").or(var("HOME").map(|h| h.join(".config")));
    for parent in [config.map(|c| c.join("pulse")), var("HOME").map(|h| h.join(".pulse"))].into_iter().flatten() {
        let entries = std::fs::read_dir(parent).into_iter().flatten().flatten();
        dirs.extend(entries.map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with("-runtime")));
    }
    dirs.push(var("PREFIX").unwrap_or_default().join("var/run/pulse"));
    dirs.push("/var/run/pulse".into());
    dirs.iter().map(|d| d.join("native")).filter(|p| p.is_absolute() && p.exists()).map(Address::Unix).collect()
}

fn connect() -> Result<Socket, String> {
    let set = std::env::var("PULSE_SERVER").ok().filter(|s| !s.trim().is_empty());
    let first = |list: &[Address]| {
        let mut last = None;
        for a in list {
            match a.connect() {
                Ok(s) => {
                    log!(Audio, "connect", server = a);
                    return Ok(s);
                }
                Err(e) => {
                    log!(Audio, "connect", server = a, error = e.to_string());
                    last = Some(e.to_string());
                }
            }
        }
        Err(last.map_or("no PulseAudio server".into(), |e| format!("PulseAudio: {e}")))
    };
    if let Some(s) = set {
        return first(&addresses(&s));
    }
    let found = first(&local());
    if found.is_err() && cfg!(target_os = "android") {
        launch()?;
        return first(&local());
    }
    found
}

/// Starts the server in Termux, where that is not done by the system. Programs with the usual
/// library do the same.
fn launch() -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut c = Command::new("pulseaudio");
    c.arg("--start").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let result = c.status();
    log!(Audio, "start server", result = result);
    match result {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err("PulseAudio could not be started".into()),
        Err(_) => Err("PulseAudio is not installed (in Termux: pkg install pulseaudio)".into()),
    }
}

/// The key that is shared with the server. Local servers can also be used without it.
fn cookie() -> Vec<u8> {
    let config = var("XDG_CONFIG_HOME").or(var("HOME").map(|h| h.join(".config")));
    let places = [var("PULSE_COOKIE"), config.map(|c| c.join("pulse/cookie")), var("HOME").map(|h| h.join(".pulse-cookie"))];
    let read = |p: &Path| std::fs::read(p).ok().filter(|c| c.len() == 256);
    places.iter().flatten().find_map(|p| read(p)).unwrap_or(vec![0; 256])
}

// ---- Messages ----

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Int(i64),
    Bool(bool),
    Text(String),
    Spec { channels: u8, rate: u32 },
    /// Of a type that is not used here.
    Other,
}

impl Value {
    fn int(&self) -> i64 {
        if let Value::Int(n) = self { *n } else { 0 }
    }
    fn text(&self) -> &str {
        if let Value::Text(s) = self { s } else { "" }
    }
}

/// The body of a command.
struct Body<'a>(&'a [u8]);

impl<'a> Body<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }
    fn text(&mut self) -> Option<&'a [u8]> {
        let n = self.0.iter().position(|b| *b == 0)?;
        Some(&self.take(n + 1)?[..n])
    }
}

/// Ends at the end of the body, or at data that cannot be read. Nothing is allocated for numbers.
impl Iterator for Body<'_> {
    type Item = Value;
    fn next(&mut self) -> Option<Value> {
        Some(match self.u8()? {
            b'L' | b'V' => Value::Int(self.u32()? as i64),
            b'B' => Value::Int(self.u8()? as i64),
            b'U' | b'R' | b'r' => Value::Int(self.i64()?),
            b'1' => Value::Bool(true),
            b'0' => Value::Bool(false),
            b't' => Value::Text(String::from_utf8_lossy(self.text()?).into_owned()),
            b'N' => Value::Text(String::new()),
            b'a' => {
                let (_, channels, rate) = (self.u8()?, self.u8()?, self.u32()?);
                Value::Spec { channels, rate }
            }
            b'm' => {
                let n = self.u8()? as usize;
                self.take(n)?;
                Value::Other
            }
            b'v' => {
                let n = self.u8()? as usize;
                self.take(4 * n)?;
                Value::Other
            }
            b'T' => {
                self.take(8)?;
                Value::Other
            }
            b'x' => {
                let n = self.u32()? as usize;
                self.take(n)?;
                Value::Other
            }
            b'P' => {
                // Entries of a key, the length and the data, up to an empty string.
                while self.u8()? == b't' {
                    self.text()?;
                    self.take(6)?.first().filter(|t| **t == b'L')?;
                    let n = u32::from_be_bytes(self.0.get(..4)?.try_into().ok()?);
                    self.take(4 + n as usize)?;
                }
                Value::Other
            }
            _ => return None,
        })
    }
}

/// A command that is being written, with room for the descriptor.
struct Message(Vec<u8>);

impl Message {
    fn new(command: u32, tag: u32) -> Self {
        Self(vec![0; 20]).u32(command).u32(tag)
    }
    fn raw(mut self, kind: u8, data: &[u8]) -> Self {
        self.0.push(kind);
        self.0.extend_from_slice(data);
        self
    }
    fn u32(self, n: u32) -> Self {
        self.raw(b'L', &n.to_be_bytes())
    }
    fn bools(mut self, list: &[bool]) -> Self {
        self.0.extend(list.iter().map(|b| if *b { b'1' } else { b'0' }));
        self
    }
    fn text(self, s: Option<&str>) -> Self {
        match s {
            Some(s) => self.raw(b't', s.as_bytes()).end(),
            None => self.raw(b'N', &[]),
        }
    }
    fn end(mut self) -> Self {
        self.0.push(0);
        self
    }
    fn data(self, d: &[u8]) -> Self {
        let mut m = self.raw(b'x', &(d.len() as u32).to_be_bytes());
        m.0.extend_from_slice(d);
        m
    }
    fn props(self, list: &[(&str, &str)]) -> Self {
        let mut m = self.raw(b'P', &[]);
        for (k, v) in list {
            // The zero at the end of a text is part of its data.
            let v = [v.as_bytes(), &[0]].concat();
            m = m.text(Some(k)).u32(v.len() as u32).data(&v);
        }
        m.raw(b'N', &[])
    }
    fn finish(mut self) -> Vec<u8> {
        descriptor(&mut self.0, CONTROL);
        self.0
    }
}

/// Fills in the first 20 bytes of a message.
fn descriptor(m: &mut [u8], channel: u32) {
    let len = m.len() as u32 - 20;
    m[..4].copy_from_slice(&len.to_be_bytes());
    m[4..8].copy_from_slice(&channel.to_be_bytes());
    m[8..20].fill(0);
}

struct Client {
    socket: Socket,
    /// The body of the last message.
    body: Vec<u8>,
    tag: u32,
}

impl Client {
    /// Reads a message and returns its channel.
    fn read(&mut self) -> io::Result<u32> {
        let mut head = [0; 20];
        self.socket.read_exact(&mut head)?;
        let word = |i: usize| u32::from_be_bytes(head[i..i + 4].try_into().unwrap());
        let len = word(0) as usize;
        if len > 16 << 20 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.body.resize(len, 0);
        self.socket.read_exact(&mut self.body)?;
        Ok(word(4))
    }

    /// Sends a command and waits for the reply, whose values are returned.
    fn call(&mut self, command: u32, fill: impl FnOnce(Message) -> Message) -> Result<Vec<Value>, String> {
        self.tag += 1;
        let text = |e: io::Error| match e.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => "PulseAudio: no answer".to_string(),
            _ => format!("PulseAudio: {e}"),
        };
        self.socket.write_all(&fill(Message::new(command, self.tag)).finish()).map_err(text)?;
        loop {
            if self.read().map_err(text)? != CONTROL {
                continue;
            }
            let mut v = Body(&self.body);
            let (kind, tag) = (v.next().map_or(0, |v| v.int()), v.next().map_or(0, |v| v.int()));
            if tag != self.tag as i64 {
                continue;
            }
            return match kind as u32 {
                cmd::REPLY => Ok(v.collect()),
                cmd::ERROR => Err(format!("PulseAudio: {}", error(v.next().map_or(0, |v| v.int())))),
                _ => continue,
            };
        }
    }

    fn login(socket: Socket) -> Result<Self, String> {
        socket.set_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
        let mut c = Client { socket, body: vec![], tag: 0 };
        let v = c.call(cmd::AUTH, |m| m.u32(VERSION).data(&cookie()))?;
        // The upper bits are flags for shared memory.
        let version = v.first().map_or(0, Value::int) & 0xffff;
        if version < VERSION as i64 {
            return Err(format!("PulseAudio: protocol version {version} is too old"));
        }
        c.call(cmd::SET_CLIENT_NAME, |m| m.props(&[("application.name", "sgtune")]))?;
        Ok(c)
    }

    /// The names and the descriptions of the outputs.
    fn sinks(&mut self) -> Result<Vec<(String, String)>, String> {
        // The number of values for each sink in this version of the protocol.
        const VALUES: usize = 19;
        let v = self.call(cmd::GET_SINK_INFO_LIST, |m| m)?;
        Ok(v.chunks_exact(VALUES).map(|s| (s[1].text().to_string(), s[2].text().to_string())).collect())
    }
}

fn error(code: i64) -> String {
    match code {
        1 => "access denied".into(),
        5 => "no output device".into(),
        n => format!("error {n}"),
    }
}

// ---- Output ----

/// The descriptions of the outputs.
pub fn devices() -> Vec<String> {
    let sinks = connect().and_then(Client::login).and_then(|mut c| c.sinks());
    sinks.unwrap_or_default().into_iter().map(|(_, d)| d).collect()
}

/// A stream that is played until it is dropped.
pub struct Output(Socket);

impl Drop for Output {
    fn drop(&mut self) {
        // Reading and writing on the audio thread are ended by this.
        let _ = match &self.0 {
            Socket::Unix(s) => s.shutdown(Shutdown::Both),
            Socket::Tcp(s) => s.shutdown(Shutdown::Both),
        };
    }
}

pub struct Opened {
    pub out: Output,
    pub link: Link,
    pub sr: f32,
    pub name: String,
}

/// `device` is a part of a name. `buffer` is the length of a block in frames.
pub fn open(device: Option<&str>, buffer: Option<u32>) -> Result<Opened, String> {
    start(connect()?, device, buffer)
}

fn start(socket: Socket, device: Option<&str>, buffer: Option<u32>) -> Result<Opened, String> {
    let mut c = Client::login(socket)?;
    let info = c.call(cmd::GET_SERVER_INFO, |m| m)?;
    let rate = info.iter().find_map(|v| if let Value::Spec { rate, .. } = v { Some(*rate) } else { None });
    let rate = rate.unwrap_or(48000).clamp(8000, 192_000);
    let sinks = c.sinks()?;
    let sink = match device {
        Some(want) => {
            let want = want.to_lowercase();
            let is = |s: &&(String, String)| s.0.to_lowercase().contains(&want) || s.1.to_lowercase().contains(&want);
            Some(sinks.iter().find(is).ok_or(format!("no output device matches \"{want}\""))?.0.as_str())
        }
        // The default output is followed when it is changed.
        None => None,
    };
    let block = buffer.unwrap_or(512) as usize;
    let length = Length { block, target: 2 * block, most: (rate as f32 * LONGEST) as usize, fixed: buffer.is_some() };
    let v = c.call(cmd::CREATE_PLAYBACK_STREAM, |m| {
        let m = m.raw(b'a', &[&[FLOAT32LE, 2][..], &rate.to_be_bytes()].concat()).raw(b'm', &[2, 1, 2]);
        let m = m.u32(NONE).text(sink).u32(NONE).bools(&[false]);
        let m = length.write(m).u32(0);
        let volume = FULL_VOLUME.to_be_bytes();
        let m = m.raw(b'v', &[&[2][..], &volume, &volume].concat());
        // No remapping, no remixing, format, rate and channels of the device, not movable,
        // variable rate; muted; the latency of the device is set as well.
        let m = m.bools(&[false; 7]).bools(&[false, true]);
        let m = m.props(&[("media.name", "sgtune"), ("media.role", "music")]);
        // Volume is given, early requests, mute is given, keep suspended, fail when suspended. The
        // volume is left to the server, which stores it for each program.
        m.bools(&[false; 5])
    })?;
    let [channel, _, wanted] = [0, 1, 2].map(|i| v.get(i).map_or(0, Value::int));
    // The name of the device follows the format in the reply.
    let used = v.iter().find_map(|v| if let Value::Text(s) = v { Some(s.as_str()) } else { None }).unwrap_or_default();
    let name = sinks.iter().find(|s| s.0 == used).map_or(used, |s| &s.1).to_string();
    let sr = rate as f32;
    log!(Audio, "open device", name = name, sr = sr, format = "f32", buffer = block, system = "PulseAudio");
    let (engine, link) = pair(sr);
    let text = |e: io::Error| format!("PulseAudio: {e}");
    c.socket.set_timeout(None).map_err(text)?;
    let out = Output(c.socket.try_clone().map_err(text)?);
    let shared = engine.shared.clone();
    let run = move || {
        let mut s = Stream { c, channel: channel as u32, wanted: wanted as usize, length, engine, shared, sr };
        // This is also reached after the stream was closed, when it is no longer read by anyone.
        if s.run().is_err() {
            s.shared.lost.store(true, Relaxed);
        }
    };
    std::thread::Builder::new().name("audio".into()).spawn(run).map_err(text)?;
    Ok(Opened { out, link, sr, name })
}

/// The length of the buffer on the server, in frames.
struct Length {
    block: usize,
    target: usize,
    most: usize,
    /// Given by the user, so it is not changed.
    fixed: bool,
}

impl Length {
    /// Writes the target length, the length at which playback is started, and the smallest request.
    fn write(&self, m: Message) -> Message {
        m.u32((self.target * FRAME) as u32).u32(NONE).u32((self.block * FRAME) as u32)
    }
}

struct Stream {
    c: Client,
    channel: u32,
    /// Bytes that are requested and not yet sent.
    wanted: usize,
    length: Length,
    engine: Engine,
    shared: Arc<Shared>,
    sr: f32,
}

impl Stream {
    /// Only ended by an error, or when the socket is closed.
    fn run(&mut self) -> io::Result<()> {
        flush_denormals();
        let mut samples = vec![0f32; self.length.block * 2];
        let mut message = vec![0u8; 20 + self.length.block * FRAME];
        let mut asked: Option<Instant> = None;
        loop {
            while self.wanted >= FRAME {
                let frames = (self.wanted / FRAME).min(self.length.block);
                self.render(&mut samples[..frames * 2]);
                let m = &mut message[..20 + frames * FRAME];
                descriptor(m, self.channel);
                for (to, x) in m[20..].chunks_exact_mut(4).zip(&samples) {
                    to.copy_from_slice(&x.to_le_bytes());
                }
                self.c.socket.write_all(m)?;
                self.wanted -= frames * FRAME;
            }
            if asked.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
                asked = Some(Instant::now());
                // The time is only returned by the server and is not needed.
                self.send(cmd::GET_PLAYBACK_LATENCY, |m| m.raw(b'T', &[0; 8]))?;
            }
            if self.c.read()? == CONTROL {
                self.receive()?;
            }
        }
    }

    fn render(&mut self, out: &mut [f32]) {
        let begin = Instant::now();
        self.engine.process(out, 2, |x| x);
        let budget = (out.len() / 2) as f32 / self.sr;
        self.shared.set_load(begin.elapsed().as_secs_f32() / budget);
    }

    fn send(&mut self, command: u32, fill: impl FnOnce(Message) -> Message) -> io::Result<()> {
        self.c.tag += 1;
        let m = Message::new(command, self.c.tag).u32(self.channel);
        self.c.socket.write_all(&fill(m).finish())
    }

    fn receive(&mut self) -> io::Result<()> {
        let mut v = Body(&self.c.body);
        let mut int = || v.next().map_or(0, |v| v.int());
        let (kind, _tag, first) = (int() as u32, int(), int());
        match kind {
            cmd::REQUEST if first == self.channel as i64 => self.wanted += int() as usize,
            cmd::UNDERFLOW => {
                self.shared.xruns.fetch_add(1, Relaxed);
                let l = &mut self.length;
                if !l.fixed && l.target < l.most {
                    l.target = (l.target * 2).min(l.most);
                    let (channel, tag) = (self.channel, self.c.tag + 1);
                    self.c.tag = tag;
                    let m = Message::new(cmd::SET_PLAYBACK_STREAM_BUFFER_ATTR, tag).u32(channel).u32(NONE);
                    // The latency of the device is set as well, without early requests.
                    let m = self.length.write(m).bools(&[true, false]);
                    self.c.socket.write_all(&m.finish())?;
                }
            }
            cmd::PLAYBACK_STREAM_KILLED => return Err(io::ErrorKind::ConnectionAborted.into()),
            cmd::REPLY => {
                // Only the reply about the latency has nine values: that of the device, of a
                // source, whether it is playing, two times, the ends of the buffer, two counters.
                let mut v = [0; 9];
                let count = Body(&self.c.body).skip(2).zip(&mut v).map(|(from, to)| *to = from.int()).count();
                if count == v.len() {
                    let (device, write, read) = (v[0], v[5], v[6]);
                    let queued = (write - read).max(0) as f64 / FRAME as f64 / self.sr as f64;
                    let us = device as f64 + queued * 1e6;
                    self.shared.latency_us.store(us.clamp(0.0, 500_000.0) as u32, Relaxed);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_addresses_are_read() {
        let tcp = |h: &str, p| Address::Tcp(h.into(), p);
        let list = addresses("unix:/a/native {0c5f}/b tcp:host:99 127.0.0.1 tcp6:[::1]:7 [::1]");
        let unix = |p: &str| Address::Unix(p.into());
        assert_eq!(list, [unix("/a/native"), unix("/b"), tcp("host", 99), tcp("127.0.0.1", 4713), tcp("::1", 7), tcp("::1", 4713)]);
    }

    #[test]
    fn values_are_read_as_written() {
        let m = Message::new(7, 9).text(Some("name")).text(None).props(&[("a", "b"), ("c", "")]).bools(&[true, false]);
        let m = m.data(&[1, 2, 3]).raw(b'a', &[5, 2, 0, 0, 0xbb, 0x80]).raw(b'r', &(-5i64).to_be_bytes()).finish();
        assert_eq!(m.len(), 20 + u32::from_be_bytes(m[..4].try_into().unwrap()) as usize);
        let v: Vec<Value> = Body(&m[20..]).collect();
        let text = |s: &str| Value::Text(s.into());
        let end = [Value::Bool(true), Value::Bool(false), Value::Other, Value::Spec { channels: 2, rate: 48000 }, Value::Int(-5)];
        assert_eq!(v[..5], [Value::Int(7), Value::Int(9), text("name"), text(""), Value::Other]);
        assert_eq!(v[5..], end);
        // Data that ends too early is no reason for a panic.
        for n in 20..m.len() {
            Body(&m[20..n]).count();
        }
    }

    /// Answers like a server with one output, up to the start of the stream.
    fn serve(c: &mut Client) {
        let format = |m: Message| m.raw(b'a', &[5, 2, 0, 0, 0xac, 0x44]);
        loop {
            c.read().unwrap();
            let v: Vec<i64> = Body(&c.body).take(2).map(|v| v.int()).collect();
            let m = Message::new(cmd::REPLY, v[1] as u32);
            let m = match v[0] as u32 {
                cmd::AUTH => m.u32(35),
                cmd::SET_CLIENT_NAME => m.u32(1),
                cmd::GET_SERVER_INFO => format(m.text(Some("server")).text(Some("1"))),
                cmd::GET_SINK_INFO_LIST => {
                    let m = m.u32(3).text(Some("out")).text(Some("Speakers"));
                    (0..16).fold(m, |m, i| m.u32(i))
                }
                cmd::CREATE_PLAYBACK_STREAM => format(m.u32(4).u32(5).u32(8192)).u32(3).text(Some("out")),
                n => panic!("unexpected command {n}"),
            };
            c.socket.write_all(&m.finish()).unwrap();
            if v[0] as u32 == cmd::CREATE_PLAYBACK_STREAM {
                return;
            }
        }
    }

    #[test]
    fn requested_audio_is_sent_and_a_lost_server_is_noticed() {
        let (a, b) = UnixStream::pair().unwrap();
        b.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let server = std::thread::spawn(move || {
            let mut c = Client { socket: Socket::Unix(b), body: vec![], tag: 0 };
            serve(&mut c);
            let audio = |c: &mut Client, n: usize| {
                let mut sum = 0;
                while sum < n {
                    if c.read().unwrap() == 4 {
                        sum += c.body.len();
                    }
                }
                sum
            };
            assert_eq!(audio(&mut c, 8192), 8192);
            c.socket.write_all(&Message::new(cmd::REQUEST, NONE).u32(4).u32(800).finish()).unwrap();
            assert_eq!(audio(&mut c, 800), 800);
            // After a dropout, a longer buffer is requested.
            c.socket.write_all(&Message::new(cmd::UNDERFLOW, NONE).u32(4).finish()).unwrap();
            loop {
                c.read().unwrap();
                let v: Vec<i64> = Body(&c.body).map(|v| v.int()).collect();
                if v[0] == cmd::SET_PLAYBACK_STREAM_BUFFER_ATTR as i64 {
                    assert_eq!(v[4], 2048 * FRAME as i64);
                    break;
                }
            }
        });
        let o = start(Socket::Unix(a), Some("speak"), None).unwrap();
        assert_eq!((o.name.as_str(), o.sr), ("Speakers", 44100.0));
        server.join().unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !o.link.shared.lost.load(Relaxed) {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(o.link.shared.xruns.load(Relaxed), 1);
    }

    #[test]
    fn a_missing_device_is_reported() {
        let (a, b) = UnixStream::pair().unwrap();
        std::thread::spawn(move || serve(&mut Client { socket: Socket::Unix(b), body: vec![], tag: 0 }));
        let e = start(Socket::Unix(a), Some("headphones"), None).err().unwrap();
        assert!(e.contains("headphones"), "{e}");
    }
}
