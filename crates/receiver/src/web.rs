//! Phone-browser camera (no app install): an HTTPS page on the LAN captures the
//! camera, encodes H.264 with WebCodecs and sends ordinary protocol packets
//! over a WebSocket. Each WebSocket is bridged to a loopback TCP port that the
//! connection manager connects to like any phone, so session, decode and
//! virtual-camera code are shared.
//!
//! Browsers only allow camera access on HTTPS, so the page is served with a
//! self-signed certificate (the phone shows a one-time warning). A random token
//! in the URL keeps other LAN devices from pushing video into the camera.

use crate::conn::{lock, Approval, Shared};
use crate::settings;
use anyhow::{anyhow, bail, Context, Result};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream, UdpSocket};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, Role};
use tungstenite::{Message, WebSocket};

pub const PORT: u16 = 47810;
/// One page for both modes; it also lives on GitHub Pages for internet mode (remote.rs).
const PAGE: &str = include_str!("../../../docs/index.html");

type Tls = StreamOwned<ServerConnection, TcpStream>;

pub fn spawn(shared: Arc<Shared>) {
    if lock(&shared.settings).web_token.is_empty() {
        if let Err(e) = new_link(&shared) {
            lock(&shared.state).web_error = Some(e.to_string());
            return;
        }
    }
    let s = shared.clone();
    // The LAN address can change (Wi-Fi roam, DHCP); keep the QR code current.
    thread::spawn(move || loop {
        let t = lock(&s.settings).web_token.clone();
        let url = lan_ip().map_or_else(String::new, |ip| format!("https://{ip}:{PORT}/?k={t}"));
        let changed = {
            let mut st = lock(&s.state);
            st.web_url != url && {
                st.web_url = url;
                true
            }
        };
        if changed {
            s.repaint();
        }
        thread::sleep(Duration::from_secs(5));
    });
    thread::spawn(move || {
        if let Err(e) = serve(&shared, PORT) {
            lock(&shared.state).web_error = Some(format!("Browser mode unavailable: {e:#}"));
            shared.repaint();
        }
    });
}

/// A fresh secret for both QR links. The old links stop working, every approved
/// phone has to be allowed again, and any phone browser streaming now is dropped.
pub fn new_link(shared: &Shared) -> Result<()> {
    let token: String = random::<16>()?.iter().map(|x| format!("{x:02x}")).collect();
    {
        let mut s = lock(&shared.settings);
        s.web_token = token;
        s.allowed_phones.clear();
        s.save();
    }
    lock(&shared.state).browser = None;
    shared.drop_session();
    crate::remote::rekey(shared);
    shared.repaint();
    Ok(())
}

/// Same answer as `a == b`, but takes as long whether or not they match early,
/// so the token can't be guessed byte by byte from response times.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// A new phone browser must be allowed on the PC once (a leaked link alone isn't
/// enough). Blocks until the user answers, for at most a minute.
pub(crate) fn approve(shared: &Shared, device: &str, label: &str) -> bool {
    if device.len() != 32 || !device.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    if lock(&shared.settings)
        .allowed_phones
        .iter()
        .any(|d| same(d, device))
    {
        return true;
    }
    {
        let mut st = lock(&shared.state);
        st.denied
            .retain(|(_, t)| t.elapsed() < Duration::from_secs(60));
        if st.approval.is_some() || st.denied.iter().any(|(d, _)| d == device) {
            return false; // one prompt at a time; a denied phone waits a minute
        }
        let label: String = label
            .chars()
            .filter(|c| c.is_alphanumeric() || " ·-()".contains(*c))
            .take(40)
            .collect();
        st.approval = Some(Approval {
            device: device.into(),
            label,
            answer: None,
        });
    }
    shared.repaint();
    let start = Instant::now();
    let ok = loop {
        thread::sleep(Duration::from_millis(100));
        let mut st = lock(&shared.state);
        let answer = st.approval.as_ref().and_then(|a| a.answer);
        if answer.is_some() || start.elapsed() > Duration::from_secs(60) {
            st.approval = None;
            let ok = answer == Some(true);
            if !ok {
                st.denied.push((device.into(), Instant::now()));
            }
            break ok;
        }
    };
    if ok {
        let mut s = lock(&shared.settings);
        s.allowed_phones.push(device.into());
        s.save();
    }
    shared.repaint();
    ok
}

/// `%XX` and `+` decoding for a query value.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).and_then(|&c| (c as char).to_digit(16));
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let (Some(h), Some(l)) = (digit(i + 1), digit(i + 2)) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut b)
        .map_err(|_| anyhow!("no secure random source"))?;
    Ok(b)
}

/// The address other LAN devices reach this PC on. Connecting a UDP socket
/// sends no packets; it only asks the OS which local address routes off-box.
pub(crate) fn lan_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

fn tls_config() -> Result<ServerConfig> {
    // Reuse one certificate so the phone's "proceed anyway" choice sticks.
    let dir = settings::dir().context("%APPDATA% not set")?;
    let (cp, kp) = (dir.join("web-cert.der"), dir.join("web-key.der"));
    let (cert, key) = match (std::fs::read(&cp), std::fs::read(&kp)) {
        (Ok(c), Ok(k)) => (c, k),
        _ => {
            let key = rcgen::KeyPair::generate()?;
            let mut p = rcgen::CertificateParams::new(vec!["freecam-phone.local".to_string()])?;
            p.distinguished_name
                .push(rcgen::DnType::CommonName, "FreeCam Phone");
            let cert = p.self_signed(&key)?;
            let (c, k) = (cert.der().to_vec(), key.serialize_der());
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(&cp, &c);
            let _ = std::fs::write(&kp, &k);
            (c, k)
        }
    };
    Ok(
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert)],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
            )?,
    )
}

fn serve(shared: &Arc<Shared>, port: u16) -> Result<()> {
    let cfg = Arc::new(tls_config()?);
    let listener = TcpListener::bind(("0.0.0.0", port)).with_context(|| format!("port {port}"))?;
    for sock in listener.incoming().flatten() {
        let (cfg, shared) = (cfg.clone(), shared.clone());
        thread::spawn(move || {
            let _ = handle(sock, cfg, &shared);
        });
    }
    Ok(())
}

fn handle(sock: TcpStream, cfg: Arc<ServerConfig>, shared: &Shared) -> Result<()> {
    sock.set_read_timeout(Some(Duration::from_secs(10)))?;
    sock.set_nodelay(true)?;
    let mut tls = StreamOwned::new(ServerConnection::new(cfg)?, sock);
    let head = read_head(&mut tls)?;
    let target = head.split_whitespace().nth(1).unwrap_or("");
    let ws_key = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case("sec-websocket-key")
            .then(|| v.trim().to_string())
    });
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let param = |name: &str| {
        query
            .split('&')
            .find_map(|kv| {
                kv.split_once('=')
                    .filter(|(k, _)| *k == name)
                    .map(|(_, v)| unescape(v))
            })
            .unwrap_or_default()
    };
    let token = lock(&shared.settings).web_token.clone();
    match (path, ws_key) {
        ("/", _) => respond(&mut tls, "200 OK", "text/html; charset=utf-8", PAGE)?,
        ("/ws", Some(key)) if same(&param("k"), &token) => {
            // A page from before 0.5.1 sends no phone id: tell it to reload, don't stay silent.
            let outdated = param("d").is_empty();
            if !outdated && !approve(shared, &param("d"), &param("n")) {
                return Ok(respond(
                    &mut tls,
                    "403 Forbidden",
                    "text/plain",
                    "not allowed",
                )?);
            }
            write!(
                tls,
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {}\r\n\r\n",
                tungstenite::handshake::derive_accept_key(key.as_bytes())
            )?;
            tls.flush()?;
            let mut ws = WebSocket::from_raw_socket(tls, Role::Server, None);
            if outdated {
                let reason = CloseFrame {
                    code: CloseCode::Normal,
                    reason: "reload".into(),
                };
                let _ = ws.close(Some(reason));
                let _ = ws.flush();
                return Ok(());
            }
            bridge(shared, ws)?;
        }
        ("/ws", _) => respond(&mut tls, "403 Forbidden", "text/plain", "not allowed")?,
        _ => respond(&mut tls, "404 Not Found", "text/plain", "not found")?,
    }
    Ok(())
}

fn read_head(r: &mut impl Read) -> Result<String> {
    let mut buf = Vec::new();
    let mut b = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        if buf.len() > 16 * 1024 {
            bail!("request header too large");
        }
        let n = r.read(&mut b)?;
        if n == 0 {
            bail!("closed");
        }
        buf.extend_from_slice(&b[..n]);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn respond(w: &mut Tls, status: &str, ctype: &str, body: &str) -> io::Result<()> {
    write!(
        w,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    w.flush()
}

/// Offers the browser to the connection manager on a loopback port and pumps
/// bytes both ways until either side closes.
fn bridge(shared: &Shared, ws: WebSocket<Tls>) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    lock(&shared.state).browser = Some(port);
    shared.drop_session();
    let r = accept_within(&listener, Duration::from_secs(10)).and_then(|local| pump(ws, local));
    let mut st = lock(&shared.state);
    if st.browser == Some(port) {
        st.browser = None;
    }
    r
}

fn accept_within(l: &TcpListener, limit: Duration) -> Result<TcpStream> {
    l.set_nonblocking(true)?;
    let t = Instant::now();
    loop {
        match l.accept() {
            Ok((s, _)) => {
                s.set_nonblocking(false)?;
                s.set_nodelay(true)?;
                return Ok(s);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && t.elapsed() < limit => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn pump(mut ws: WebSocket<Tls>, mut local: TcpStream) -> Result<()> {
    // ponytail: one thread polls the WebSocket every 1 ms (a WebSocket can't be
    // split across threads); fine at camera frame rates.
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let mut rd = local.try_clone()?;
    thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(n @ 1..) = rd.read(&mut buf) {
            if tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    ws.get_mut().sock.set_nonblocking(true)?;
    let would_block = |e: &tungstenite::Error| matches!(e, tungstenite::Error::Io(e) if e.kind() == io::ErrorKind::WouldBlock);
    let r = (|| -> Result<()> {
        loop {
            let mut idle = true;
            match ws.read() {
                Ok(Message::Binary(b)) => {
                    local.write_all(&b)?;
                    idle = false;
                }
                Ok(Message::Close(_)) => return Ok(()),
                Ok(_) => idle = false,
                Err(e) if would_block(&e) => {}
                Err(e) => return Err(e.into()),
            }
            loop {
                match rx.try_recv() {
                    Ok(b) => {
                        idle = false;
                        match ws.write(Message::Binary(b.into())) {
                            Err(e) if !would_block(&e) => return Err(e.into()),
                            _ => {}
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                }
            }
            match ws.flush() {
                Err(e) if !would_block(&e) => return Err(e.into()),
                _ => {}
            }
            if idle {
                thread::sleep(Duration::from_millis(1));
            }
        }
    })();
    let _ = local.shutdown(Shutdown::Both);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_compare_and_query_decoding() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd") && !same("abc", "ab") && !same("", "a"));
        assert_eq!(
            unescape("Android%20phone+%C2%B7%20Chrome"),
            "Android phone · Chrome"
        );
        assert_eq!(unescape("50%"), "50%");
        assert_eq!(unescape("%zz%4"), "%zz%4");
    }
}
