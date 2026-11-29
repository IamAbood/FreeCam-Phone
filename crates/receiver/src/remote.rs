//! Internet mode for the phone browser: works when the phone isn't on this PC's
//! Wi-Fi. The page (GitHub Pages) and this app swap a WebRTC offer/answer through
//! public MQTT brokers, then the camera streams straight to this PC over WebRTC.
//!
//! The QR link is `PAGE#<web_token>`; browsers never send the part after `#` to a
//! server. The token derives an MQTT topic and an AES-256-GCM key, so the brokers
//! only relay random-looking bytes, and our answer carries our DTLS fingerprint,
//! so someone watching the broker can't step into the middle.
//!
//! Like web.rs, a session is bridged to a loopback TCP port that the connection
//! manager reads as ordinary protocol packets: data-channel messages pass through
//! as-is, and each received H.264 frame becomes a VideoFrame packet.

use crate::conn::{lock, Shared};
use crate::web::{approve, lan_ip, random};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::Aes256Gcm;
use anyhow::{anyhow, bail, Result};
use protocol::{try_decode, write_packet, Control, Packet, FLAG_KEYFRAME};
use rumqttc::{
    Client, Event as MqEvent, MqttOptions, Packet as MqPacket, QoS, TlsConfiguration, Transport,
};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use str0m::change::{SdpAnswer, SdpOffer};
use str0m::channel::ChannelId;
use str0m::media::{KeyframeRequestKind, MediaKind, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};

/// The phone page, served by GitHub Pages from docs/ in the repository.
pub const PAGE: &str = "https://iamabood.github.io/FreeCam-Phone/";
/// (host, port, login). The page reaches the same brokers over WebSockets; the last
/// one takes browsers on port 443, for phone networks that block other ports.
type Login = Option<(&'static str, &'static str)>;
const BROKERS: &[(&str, u16, Login)] = &[
    ("broker.emqx.io", 8883, None),
    ("broker.hivemq.com", 8883, None),
    ("public.cloud.shiftr.io", 8883, Some(("public", "public"))),
];
const STUN: &[&str] = &["stun.l.google.com:19302", "stun.cloudflare.com:3478"];

/// Topic and key, both derived from the link secret (they change with "New link").
#[derive(Clone)]
struct Keys {
    key: [u8; 32],
    topic: String,
}

impl Keys {
    fn from_token(token: &str) -> Option<Keys> {
        let secret = unhex(token)?;
        let t = hex(&hash("freecam-web-topic", &secret));
        Some(Keys {
            key: hash("freecam-web-key", &secret),
            topic: format!("freecam/web/{}", &t[..32]),
        })
    }
}

struct Signal {
    shared: Arc<Shared>,
    keys: Mutex<Keys>,
    /// One slot per broker (None while disconnected), to re-subscribe on a new link.
    clients: Mutex<Vec<Option<Client>>>,
    /// Offer ids already answered (the page re-sends until it hears back).
    seen: Mutex<VecDeque<String>>,
    online: AtomicUsize,
}

static SIGNAL: OnceLock<Arc<Signal>> = OnceLock::new();

/// Told to an out-of-date page; newer pages reload themselves when they see it.
pub(crate) const RELOAD: &str = "This page is out of date. Reload it.";

/// Offers older than this (or this far in the future) are replays and get ignored.
const FRESH_MS: u64 = 10 * 60 * 1000;

pub fn spawn(shared: Arc<Shared>) {
    let token = lock(&shared.settings).web_token.clone();
    let Some(keys) = Keys::from_token(&token) else {
        return;
    };
    let _ = rustls::crypto::ring::default_provider().install_default();
    // rumqttc's default TLS setup panics if Windows' certificate store can't be read.
    let Ok(tls) = std::panic::catch_unwind(TlsConfiguration::default) else {
        lock(&shared.state).remote_error = Some("Internet mode: can't load certificates".into());
        return;
    };
    let sig = SIGNAL.get_or_init(|| {
        Arc::new(Signal {
            shared,
            keys: Mutex::new(keys),
            clients: Mutex::new(vec![None; BROKERS.len()]),
            seen: Mutex::new(VecDeque::new()),
            online: AtomicUsize::new(0),
        })
    });
    for (i, &(host, port, login)) in BROKERS.iter().enumerate() {
        let (sig, tls) = (sig.clone(), tls.clone());
        thread::spawn(move || sig.broker_loop(i, host, port, login, tls));
    }
}

/// After "New link": listen on the new topic only, with the new key.
pub fn rekey(shared: &Shared) {
    let Some(sig) = SIGNAL.get() else { return };
    let Some(new) = Keys::from_token(&lock(&shared.settings).web_token) else {
        return;
    };
    let old = std::mem::replace(&mut *lock(&sig.keys), new.clone());
    for c in lock(&sig.clients).iter().flatten() {
        let _ = c.try_unsubscribe(format!("{}/b", old.topic));
        let _ = c.try_subscribe(format!("{}/b", new.topic), QoS::AtLeastOnce);
    }
}

impl Signal {
    fn set_online(&self, delta: isize) {
        let n = self
            .online
            .fetch_add(delta as usize, Ordering::SeqCst)
            .wrapping_add(delta as usize);
        lock(&self.shared.state).remote_ready = n > 0;
        self.shared.repaint();
    }

    fn broker_loop(
        self: Arc<Self>,
        i: usize,
        host: &'static str,
        port: u16,
        login: Login,
        tls: TlsConfiguration,
    ) {
        loop {
            let id = random::<8>().map_or_else(|_| "fc".into(), |b| format!("fc{}", hex(&b)));
            let mut opts = MqttOptions::new(id, host, port);
            opts.set_keep_alive(Duration::from_secs(30));
            if let Some((user, pass)) = login {
                opts.set_credentials(user, pass);
            }
            opts.set_transport(Transport::tls_with_config(tls.clone()));
            let (client, mut conn) = Client::new(opts, 16);
            let mut up = false;
            for ev in conn.iter() {
                match ev {
                    Ok(MqEvent::Incoming(MqPacket::ConnAck(_))) => {
                        let topic = lock(&self.keys).topic.clone();
                        let _ = client.try_subscribe(format!("{topic}/b"), QoS::AtLeastOnce);
                        lock(&self.clients)[i] = Some(client.clone());
                        if !up {
                            up = true;
                            self.set_online(1);
                        }
                    }
                    Ok(MqEvent::Incoming(MqPacket::Publish(p))) => {
                        let (me, c) = (self.clone(), client.clone());
                        thread::spawn(move || me.on_offer(&c, &p.topic, &p.payload));
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            lock(&self.clients)[i] = None;
            if up {
                self.set_online(-1);
            }
            thread::sleep(Duration::from_secs(5));
        }
    }

    /// Offer = "<id>\n<unix ms>\n<device>\n<label>\n<sdp>";
    /// reply = "<id>\n<sdp>" or "<id>\n!<error>".
    fn on_offer(&self, client: &Client, topic: &str, payload: &[u8]) {
        let keys = lock(&self.keys).clone();
        if topic != format!("{}/b", keys.topic) {
            return; // an old link's topic
        }
        let Some(plain) = open(&keys.key, payload) else {
            return;
        };
        let text = String::from_utf8_lossy(&plain);
        let mut parts = text.splitn(5, '\n');
        let id = parts.next().unwrap_or_default();
        let (ts, device, label, sdp) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        {
            let mut seen = lock(&self.seen);
            if id.is_empty() || seen.iter().any(|s| s == id) {
                return;
            }
            seen.push_back(id.to_string());
            if seen.len() > 200 {
                seen.pop_front();
            }
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        // Errors are answered, not dropped, so the phone can say what's wrong.
        // (Only someone with the link's key can read them, and they reveal nothing.)
        let body = if ts.parse::<u64>().is_err() {
            format!("!{RELOAD}") // a page from before 0.5.1 (no time or phone id)
        } else if ts
            .parse::<u64>()
            .map_or(true, |t| t.abs_diff(now) > FRESH_MS)
        {
            // A replayed (recorded) offer, or a phone clock that's way off.
            "!Your phone's clock doesn't match this PC's. Turn on automatic date and time on the phone.".to_string()
        } else if !approve(&self.shared, device, label) {
            "!Not allowed on the PC. Tap Allow there when it asks.".to_string()
        } else {
            match answer(self.shared.clone(), sdp) {
                Ok(a) => a.to_sdp_string(),
                Err(e) => format!("!{e:#}"),
            }
        };
        if let Ok(sealed) = seal(&keys.key, format!("{id}\n{body}").as_bytes()) {
            let _ =
                client.try_publish(format!("{}/h", keys.topic), QoS::AtLeastOnce, false, sealed);
        }
    }
}

fn answer(shared: Arc<Shared>, sdp: &str) -> Result<SdpAnswer> {
    let offer = SdpOffer::from_sdp_string(sdp).map_err(|e| anyhow!("bad offer: {e}"))?;
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    let ip = lan_ip().ok_or_else(|| anyhow!("this PC has no network"))?;
    let local = SocketAddr::new(ip, sock.local_addr()?.port());
    let mut rtc = RtcConfig::new()
        .clear_codecs()
        .enable_h264(true)
        .build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp")?);
    // Our public address, so phones on other networks can reach us.
    if let Some(public) = stun(&sock) {
        if let Ok(c) = Candidate::server_reflexive(public, local, "udp") {
            rtc.add_local_candidate(c);
        }
    }
    let answer = rtc.sdp_api().accept_offer(offer)?;
    thread::spawn(move || {
        let r = run(&mut rtc, &sock, local, &shared);
        rtc.disconnect();
        if let Err(e) = r {
            lock(&shared.state).remote_error = Some(format!("Internet session ended: {e:#}"));
            shared.repaint();
        }
    });
    Ok(answer)
}

/// The connection manager's end of the bridge, once it has connected.
struct Link {
    tcp: TcpStream,
    from_mgr: mpsc::Receiver<Vec<u8>>,
}

fn run(rtc: &mut Rtc, sock: &UdpSocket, local: SocketAddr, shared: &Shared) -> Result<()> {
    let start = Instant::now();
    let mut video: Option<Mid> = None;
    let mut chan: Option<ChannelId> = None;
    let mut listener: Option<(TcpListener, u16)> = None;
    let mut link: Option<Link> = None;
    let mut early = Vec::new(); // page packets that arrive before the manager connects
    let mut pending = Vec::new(); // manager bytes not yet a whole packet
    let mut buf = vec![0u8; 2000];
    let r = (|| -> Result<()> {
        loop {
            if link.is_none() && start.elapsed() > Duration::from_secs(30) {
                bail!("timed out connecting");
            }
            if let (Some((l, _)), None) = (&listener, &link) {
                match l.accept() {
                    Ok((s, _)) => {
                        s.set_nonblocking(false)?;
                        s.set_nodelay(true)?;
                        let mut tcp = s;
                        tcp.write_all(&early)?;
                        early.clear();
                        link = Some(Link {
                            from_mgr: reader(tcp.try_clone()?),
                            tcp,
                        });
                        keyframe(rtc, video);
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                    Err(e) => return Err(e.into()),
                }
            }
            if let Some(l) = &link {
                loop {
                    match l.from_mgr.try_recv() {
                        Ok(b) => pending.extend_from_slice(&b),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return Ok(()), // manager dropped us
                    }
                }
            }
            // Manager → page: pings and camera controls, one packet per message.
            loop {
                match try_decode(&pending) {
                    Ok(Some((p, n))) => {
                        if matches!(p, Packet::Control(Control::RequestKeyframe)) {
                            keyframe(rtc, video);
                        }
                        if let Some(mut ch) = chan.and_then(|id| rtc.channel(id)) {
                            let _ = ch.write(true, &pending[..n]);
                        }
                        pending.drain(..n);
                    }
                    Ok(None) => break,
                    Err(_) => {
                        pending.clear();
                        break;
                    }
                }
            }
            let timeout = loop {
                match rtc.poll_output()? {
                    Output::Timeout(t) => break t,
                    Output::Transmit(t) => {
                        let _ = sock.send_to(&t.contents, t.destination);
                    }
                    Output::Event(e) => match e {
                        Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                            return Ok(())
                        }
                        Event::ChannelClose(_) => return Ok(()),
                        Event::MediaAdded(m) if m.kind == MediaKind::Video => video = Some(m.mid),
                        // "ctl" carries packets both ways; "audio" (lossy) only brings mic frames.
                        Event::ChannelOpen(id, label) if label == "ctl" => {
                            chan = Some(id);
                            // Now offer the session to the connection manager (it wins over phones).
                            let l = TcpListener::bind(("127.0.0.1", 0))?;
                            l.set_nonblocking(true)?;
                            let port = l.local_addr()?.port();
                            lock(&shared.state).browser = Some(port);
                            lock(&shared.state).remote_error = None;
                            shared.drop_session();
                            listener = Some((l, port));
                        }
                        Event::ChannelData(d) => match &mut link {
                            Some(l) => l.tcp.write_all(&d.data)?,
                            None => early.extend_from_slice(&d.data),
                        },
                        Event::MediaData(m) => {
                            if !m.contiguous {
                                keyframe(rtc, video);
                            }
                            if let Some(l) = &mut link {
                                let p = Packet::VideoFrame {
                                    pts_us: m
                                        .network_time
                                        .saturating_duration_since(start)
                                        .as_micros()
                                        as u64,
                                    flags: if has_idr(&m.data) { FLAG_KEYFRAME } else { 0 },
                                    data: m.data.to_vec(),
                                };
                                write_packet(&mut l.tcp, &p)?;
                            }
                        }
                        _ => {}
                    },
                }
            };
            let wait = timeout
                .saturating_duration_since(Instant::now())
                .clamp(Duration::from_millis(1), Duration::from_millis(5));
            sock.set_read_timeout(Some(wait))?;
            let input = match sock.recv_from(&mut buf) {
                Ok((n, source)) => match buf[..n].try_into() {
                    Ok(contents) => Input::Receive(
                        Instant::now(),
                        Receive {
                            proto: Protocol::Udp,
                            source,
                            destination: local,
                            contents,
                        },
                    ),
                    Err(_) => continue, // not WebRTC traffic
                },
                Err(_) => Input::Timeout(Instant::now()),
            };
            rtc.handle_input(input)?;
        }
    })();
    if let Some(l) = &link {
        let _ = l.tcp.shutdown(Shutdown::Both);
    }
    if let Some((_, port)) = listener {
        let mut st = lock(&shared.state);
        if st.browser == Some(port) {
            st.browser = None;
        }
    }
    r
}

/// Reads what the manager sends on its own thread.
fn reader(mut tcp: TcpStream) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut b = vec![0u8; 16 * 1024];
        while let Ok(n @ 1..) = tcp.read(&mut b) {
            if tx.send(b[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    rx
}

fn keyframe(rtc: &mut Rtc, video: Option<Mid>) {
    if let Some(mut w) = video.and_then(|m| rtc.writer(m)) {
        let _ = w.request_keyframe(None, KeyframeRequestKind::Pli);
    }
}

/// Whether an Annex-B frame holds an IDR slice (NAL type 5).
fn has_idr(b: &[u8]) -> bool {
    b.windows(4)
        .any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == 5)
}

/// Our public address as STUN servers see this socket (RFC 5389 Binding request).
pub(crate) fn stun(sock: &UdpSocket) -> Option<SocketAddr> {
    const COOKIE: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];
    let txid = random::<12>().ok()?;
    let req = [&[0x00, 0x01, 0x00, 0x00][..], &COOKIE, &txid].concat();
    for s in STUN {
        if let Some(a) = s
            .to_socket_addrs()
            .ok()
            .and_then(|mut it| it.find(SocketAddr::is_ipv4))
        {
            let _ = sock.send_to(&req, a);
        }
    }
    sock.set_read_timeout(Some(Duration::from_millis(100)))
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(1500);
    let mut b = [0u8; 512];
    while Instant::now() < deadline {
        let Ok((n, _)) = sock.recv_from(&mut b) else {
            continue;
        };
        let b = &b[..n];
        if n < 20 || b[0..2] != [0x01, 0x01] || b[4..8] != COOKIE || b[8..20] != txid {
            continue;
        }
        // Walk the attributes for XOR-MAPPED-ADDRESS (IPv4).
        let mut i = 20;
        while i + 4 <= n {
            let t = u16::from_be_bytes([b[i], b[i + 1]]);
            let l = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
            let v = b.get(i + 4..i + 4 + l)?;
            if t == 0x0020 && l >= 8 && v[1] == 0x01 {
                let port = u16::from_be_bytes([v[2], v[3]]) ^ 0x2112;
                let ip = Ipv4Addr::new(
                    v[4] ^ COOKIE[0],
                    v[5] ^ COOKIE[1],
                    v[6] ^ COOKIE[2],
                    v[7] ^ COOKIE[3],
                );
                return Some(SocketAddr::new(IpAddr::V4(ip), port));
            }
            i += 4 + l.div_ceil(4) * 4;
        }
    }
    None
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn hash(label: &str, secret: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(label.as_bytes());
    h.update(secret);
    h.finalize().into()
}

/// nonce (12) || AES-256-GCM(ciphertext + tag)
fn seal(key: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
    let nonce = random::<12>()?;
    let ct = Aes256Gcm::new(&(*key).into())
        .encrypt(&nonce.into(), plain)
        .map_err(|_| anyhow!("encrypt failed"))?;
    Ok([nonce.as_slice(), &ct].concat())
}

fn open(key: &[u8; 32], b: &[u8]) -> Option<Vec<u8>> {
    if b.len() < 12 + 16 {
        return None;
    }
    let nonce: [u8; 12] = b[..12].try_into().ok()?;
    Aes256Gcm::new(&(*key).into())
        .decrypt(&nonce.into(), &b[12..])
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_roundtrip_hex_and_idr() {
        let k = hash("freecam-web-key", &[7u8; 16]);
        let b = seal(&k, b"hello").unwrap();
        assert_eq!(open(&k, &b).unwrap(), b"hello");
        assert!(open(&hash("x", &[7u8; 16]), &b).is_none());
        assert_eq!(unhex("0aff"), Some(vec![0x0a, 0xff]));
        assert_eq!(unhex("0g"), None);
        assert!(has_idr(&[0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x65, 9]));
        assert!(!has_idr(&[0, 0, 0, 1, 0x41, 9]));
    }
}
