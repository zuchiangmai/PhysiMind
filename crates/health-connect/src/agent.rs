//! A phone's agent interface: MCP over HTTPS on this device's private IPv4 addresses, for the agents the person let
//! in for a while (the runtime opens and closes it; the plan is in the owner's notes). Only `/mcp`, only with a
//! token of the current opening, no `Origin`, a `Host` naming the address it came in on; small and slow requests are
//! cut off. The certificate is signed by the app's own CA, which may only vouch for private and loopback addresses,
//! so a computer that trusts it trusts nothing else.

use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DistinguishedName, DnType, GeneralSubtree, IsCa, Issuer, KeyPair, KeyUsagePurpose,
    NameConstraints, PKCS_ECDSA_P256_SHA256, SanType,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The app's CA: its certificate (shared with the person's computer) and its key (kept in the vault).
#[derive(Clone)]
pub struct Ca {
    pub cert_pem: String,
    pub key_pem: String,
}

/// How long a CA lasts; the runtime makes a new one before then
pub const CA_DAYS: i64 = 730;

/// The same name each time, so a leaf signed later names this CA as its issuer. `loopback`: tests only (127/8).
fn ca_params(loopback: bool) -> CertificateParams {
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "PhysiMind agent access (this device)");
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    // only the private IPv4 addresses the listener serves on (private_ipv4), and no names at all: trusted on a
    // computer, it can't vouch for any site on the internet, nor for the computer's own local services. Names must be excluded outright: an address-only permitted list leaves names unconstrained
    // (RFC 5280), and an empty base excludes every name of its form.
    let v4 = |a: [u8; 4], m: [u8; 4]| GeneralSubtree::IpAddress(CidrSubnet::V4(a, m));
    let mut permitted =
        vec![v4([10, 0, 0, 0], [255, 0, 0, 0]), v4([172, 16, 0, 0], [255, 240, 0, 0]), v4([192, 168, 0, 0], [255, 255, 0, 0])];
    if loopback {
        permitted.push(v4([127, 0, 0, 0], [255, 0, 0, 0]));
    }
    p.name_constraints = Some(NameConstraints {
        permitted_subtrees: permitted,
        excluded_subtrees: vec![GeneralSubtree::DnsName(String::new()), GeneralSubtree::Rfc822Name(String::new())],
    });
    let now = rcgen::date_time_ymd(1970, 1, 1) + Duration::from_secs(unix_now() as u64);
    p.not_before = now - Duration::from_secs(86_400);
    p.not_after = now + Duration::from_secs(CA_DAYS as u64 * 86_400);
    p
}

/// A new CA (P-256), valid for CA_DAYS.
pub fn new_ca() -> Result<Ca, String> {
    make_ca(false)
}

/// A CA that also allows 127.0.0.1, for tests that listen there.
#[doc(hidden)]
pub fn new_ca_for_loopback_tests() -> Result<Ca, String> {
    make_ca(true)
}

fn make_ca(loopback: bool) -> Result<Ca, String> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|e| e.to_string())?;
    let cert = ca_params(loopback).self_signed(&key).map_err(|e| e.to_string())?;
    Ok(Ca { cert_pem: cert.pem(), key_pem: key.serialize_pem() })
}

/// The CA certificate's SHA-256, as OpenSSL prints it (`openssl x509 -noout -fingerprint -sha256`: AB:CD:…), so
/// the person can compare it on the computer.
pub fn fingerprint(ca: &Ca) -> Result<String, String> {
    let der = pem_der(&ca.cert_pem)?;
    Ok(Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":"))
}

fn pem_der(pem: &str) -> Result<Vec<u8>, String> {
    use rustls::pki_types::pem::PemObject;
    CertificateDer::from_pem_slice(pem.as_bytes()).map(|c| c.to_vec()).map_err(|e| e.to_string())
}

/// A certificate for one opening: a new key, the addresses it listens on, valid from a little before now for
/// `minutes` and a little more (clocks differ). The chain is the leaf and the CA.
pub fn leaf(ca: &Ca, ips: &[Ipv4Addr], minutes: i64) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), String> {
    let ca_key = KeyPair::from_pem(&ca.key_pem).map_err(|e| e.to_string())?;
    let issuer = Issuer::new(ca_params(false), ca_key);
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|e| e.to_string())?;
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "PhysiMind agent access");
    p.distinguished_name = dn;
    p.subject_alt_names = ips.iter().map(|ip| SanType::IpAddress(IpAddr::V4(*ip))).collect();
    p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let now = rcgen::date_time_ymd(1970, 1, 1) + Duration::from_secs(unix_now() as u64);
    p.not_before = now - Duration::from_secs(5 * 60);
    p.not_after = now + Duration::from_secs((minutes.max(1) as u64) * 60 + 10 * 60);
    let cert = p.signed_by(&key, &issuer).map_err(|e| e.to_string())?;
    let chain = vec![cert.der().clone(), CertificateDer::from(pem_der(&ca.cert_pem)?)];
    Ok((chain, PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()))))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// A listener's TLS settings (its certificate chain and key)
pub type TlsConfig = Arc<rustls::ServerConfig>;

/// The TLS side: TLS 1.2 and 1.3 with ring's algorithms (no process-wide default provider needed).
pub fn tls_config(chain: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>) -> Result<TlsConfig, String> {
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(cfg))
}

/// What the runtime answers for. A token is checked here first (only the current opening's), before any data.
pub trait Dispatch: Send + Sync {
    /// Whether `token` belongs to the current opening
    fn known(&self, token: &str) -> bool;
    /// One MCP exchange for that token's agent: status and JSON (None: no body)
    fn mcp(&self, token: &str, method: &str, version: Option<&str>, body: &[u8]) -> (u16, Option<Value>);
    /// A request turned away for its token, counted for the person to see
    fn refused(&self);
}

const MAX_HEADERS: usize = 8 * 1024;
const MAX_BODY: usize = 1024 * 1024;
const MAX_CONNECTIONS: usize = 8;
const PER_PEER: usize = 2;
const HEAD_WITHIN: Duration = Duration::from_secs(5);
const BODY_WITHIN: Duration = Duration::from_secs(10);
const REFUSED_DELAY: Duration = Duration::from_millis(500);

/// The connections being served, by a number of their own: what `stop` cuts off
type Conns = Arc<Mutex<HashMap<u64, TcpStream>>>;

/// Listening on some addresses until stopped (or dropped).
pub struct Listener {
    stop: Arc<AtomicBool>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    conns: Conns,
    pub addrs: Vec<SocketAddr>,
}

impl Listener {
    /// Stops accepting, waits until the listening sockets are closed (the same port can be taken again at once) and
    /// cuts off every connection still open: nothing is answered once stopped (the app in the background).
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        for t in self.threads.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            let _ = t.join();
        }
        for (_, c) in self.conns.lock().unwrap_or_else(|e| e.into_inner()).drain() {
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// This device's private IPv4 addresses on its local networks: only interfaces known to be Wi-Fi, a hotspot or
/// Ethernet (iOS and macOS en*/bridge*; Android wlan*/swlan*/ap*/eth*/rndis*; Linux wl*/en*/eth*), so never a
/// cellular interface or a VPN, whatever it is called and even when it carries a private address.
pub fn private_ipv4() -> Vec<Ipv4Addr> {
    const LAN: &[&str] = &["en", "bridge", "wlan", "swlan", "wl", "ap", "eth", "rndis"];
    let mut ips: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| LAN.iter().any(|p| i.name.starts_with(p)))
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if ip.is_private() => Some(ip),
            _ => None,
        })
        .collect();
    ips.sort();
    ips.dedup();
    ips
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Listens on `port` of each of `ips` (the device's private addresses; never all of them, which would include a
/// phone's cellular network or a VPN). A port taken fails: no other port is tried, so an address the person was
/// given can't lead elsewhere.
pub fn listen(ips: &[Ipv4Addr], port: u16, tls: Arc<rustls::ServerConfig>, d: Arc<dyn Dispatch>) -> Result<Listener, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let open: Arc<Mutex<HashMap<IpAddr, usize>>> = Arc::default();
    let conns: Conns = Arc::default();
    let next = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut addrs = Vec::new();
    let mut sockets = Vec::new();
    for ip in ips {
        let l = TcpListener::bind((*ip, port)).map_err(|e| format!("{ip}:{port}: {e}"))?;
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
        addrs.push(l.local_addr().map_err(|e| e.to_string())?);
        sockets.push(l);
    }
    let mut threads = Vec::new();
    for l in sockets {
        let (stop, open, conns, next, tls, d) = (stop.clone(), open.clone(), conns.clone(), next.clone(), tls.clone(), d.clone());
        threads.push(std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                match l.accept() {
                    Ok((s, peer)) => {
                        {
                            let mut o = open.lock().unwrap_or_else(|e| e.into_inner());
                            let total: usize = o.values().sum();
                            // a peer turned away leaves no entry behind
                            if total >= MAX_CONNECTIONS || o.get(&peer.ip()).copied().unwrap_or(0) >= PER_PEER {
                                continue; // dropped: too many at once
                            }
                            *o.entry(peer.ip()).or_default() += 1;
                        }
                        let id = next.fetch_add(1, Ordering::SeqCst);
                        if let Ok(c) = s.try_clone() {
                            conns.lock().unwrap_or_else(|e| e.into_inner()).insert(id, c);
                        }
                        let (open, conns, tls, d) = (open.clone(), conns.clone(), tls.clone(), d.clone());
                        std::thread::spawn(move || {
                            // the slot is given back even if serving panics
                            let _slot = Slot { open, conns, peer: peer.ip(), id };
                            let _ = serve(s, tls, d.as_ref());
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        }));
    }
    Ok(Listener { stop, threads: Mutex::new(threads), conns, addrs })
}

/// A connection's place in the counts and the list `stop` cuts off, given back when it ends
struct Slot {
    open: Arc<Mutex<HashMap<IpAddr, usize>>>,
    conns: Conns,
    peer: IpAddr,
    id: u64,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.conns.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
        let mut o = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = o.get_mut(&self.peer) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                o.remove(&self.peer);
            }
        }
    }
}

/// The socket under TLS, with one deadline for all its reads and writes. rustls reads the socket in a loop, so a
/// timeout set once would start again with every byte a slow peer trickles in; this checks the time left before
/// each read and write.
struct Timed {
    s: TcpStream,
    until: Instant,
}

impl Timed {
    fn left(&self) -> std::io::Result<Duration> {
        self.until
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::TimedOut, "deadline"))
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.s.set_read_timeout(Some(self.left()?))?;
        self.s.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.s.set_write_timeout(Some(self.left()?))?;
        self.s.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.s.flush()
    }
}

type Tls = rustls::StreamOwned<rustls::ServerConnection, Timed>;

/// One connection, one request, then closed.
fn serve(s: TcpStream, tls: Arc<rustls::ServerConfig>, d: &dyn Dispatch) -> Result<(), String> {
    s.set_nonblocking(false).map_err(|e| e.to_string())?;
    let local = s.local_addr().map_err(|e| e.to_string())?;
    // the handshake and the head within HEAD_WITHIN of the connection, however slowly the bytes come
    let conn = rustls::ServerConnection::new(tls).map_err(|e| e.to_string())?;
    let mut t: Tls = rustls::StreamOwned::new(conn, Timed { s, until: Instant::now() + HEAD_WITHIN });
    let (status, body) = match request(&mut t, local, d) {
        Ok(r) => r,
        // no TLS session yet: there is no one to answer (writing would wait for the handshake again), just close
        Err(_) if t.conn.is_handshaking() => return Ok(()),
        Err(Bad(status)) => (status, None),
    };
    let text = body.map(|b| b.to_string()).unwrap_or_default();
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{}\r\n",
        text.len(),
        if status == 405 { "Allow: POST\r\n" } else { "" }
    );
    t.sock.until = Instant::now() + BODY_WITHIN;
    t.write_all(head.as_bytes()).and_then(|_| t.write_all(text.as_bytes())).and_then(|_| t.flush()).map_err(|e| e.to_string())?;
    t.conn.send_close_notify();
    let _ = t.flush();
    Ok(())
}

struct Bad(u16);

/// Some bytes, within the stream's deadline.
fn read_some(t: &mut Tls, buf: &mut [u8]) -> Result<usize, Bad> {
    t.read(buf)
        .map_err(|e| if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) { Bad(408) } else { Bad(400) })
}

fn request(t: &mut Tls, local: SocketAddr, d: &dyn Dispatch) -> Result<(u16, Option<Value>), Bad> {
    // the head, handshake included, within its time
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEADERS {
            return Err(Bad(413));
        }
        let n = read_some(t, &mut chunk)?;
        if n == 0 {
            return Err(Bad(400));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut req = httparse::Request::new(&mut headers);
    if !matches!(req.parse(&buf[..head_end]), Ok(httparse::Status::Complete(_))) {
        return Err(Bad(400));
    }
    let method = req.method.unwrap_or("").to_string();
    let path = req.path.unwrap_or("").split('?').next().unwrap_or("").to_string();
    let get = |k: &str| req.headers.iter().find(|h| h.name.eq_ignore_ascii_case(k)).and_then(|h| std::str::from_utf8(h.value).ok());
    if path != "/mcp" {
        return Ok((404, None));
    }
    // a web page (a browser always sends Origin) never gets in
    if get("Origin").is_some() {
        return Ok((403, Some(json!({ "error": "origin" }))));
    }
    // the address it came in on, exactly (a name pointed here by a page can't use it)
    if get("Host") != Some(format!("{}:{}", local.ip(), local.port()).as_str()) {
        return Ok((403, Some(json!({ "error": "host" }))));
    }
    // the token first: nothing else is looked at for a stranger (403, never 401: that would send clients to OAuth)
    let token = get("Authorization").and_then(|v| v.strip_prefix("Bearer ")).map(str::trim).unwrap_or("").to_string();
    if token.is_empty() || !d.known(&token) {
        d.refused();
        std::thread::sleep(REFUSED_DELAY);
        return Ok((403, Some(json!({ "error": "forbidden" }))));
    }
    let version = get("MCP-Protocol-Version").map(str::to_string);
    if method != "POST" {
        return Ok(d.mcp(&token, &method, version.as_deref(), &[]));
    }
    if get("Transfer-Encoding").is_some() {
        return Err(Bad(411));
    }
    let len: usize = get("Content-Length").and_then(|v| v.trim().parse().ok()).ok_or(Bad(411))?;
    if len > MAX_BODY {
        return Err(Bad(413));
    }
    let mut body = buf[head_end..].to_vec();
    t.sock.until = Instant::now() + BODY_WITHIN;
    while body.len() < len {
        let n = read_some(t, &mut chunk)?;
        if n == 0 {
            return Err(Bad(400));
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Ok(d.mcp(&token, "POST", version.as_deref(), &body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Fake {
        refused: AtomicUsize,
    }

    impl Dispatch for Fake {
        fn known(&self, token: &str) -> bool {
            token == "hk_good"
        }
        fn mcp(&self, _: &str, method: &str, _: Option<&str>, body: &[u8]) -> (u16, Option<Value>) {
            if method != "POST" {
                return (405, None);
            }
            (200, Some(json!({ "echo": String::from_utf8_lossy(body) })))
        }
        fn refused(&self) {
            self.refused.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn client(ca: &Ca) -> Arc<rustls::ClientConfig> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(pem_der(&ca.cert_pem).unwrap())).unwrap();
        Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    }

    /// A raw HTTPS request (the client checks the CA and the address), its status line and body
    fn ask(cfg: Arc<rustls::ClientConfig>, addr: SocketAddr, head: &str, body: &str) -> Result<(u16, String), String> {
        let name = rustls::pki_types::ServerName::IpAddress(addr.ip().into());
        let conn = rustls::ClientConnection::new(cfg, name).map_err(|e| e.to_string())?;
        let s = TcpStream::connect(addr).map_err(|e| e.to_string())?;
        let mut t = rustls::StreamOwned::new(conn, s);
        t.write_all(format!("{head}\r\n\r\n{body}").as_bytes()).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        let _ = t.read_to_end(&mut out);
        let text = String::from_utf8_lossy(&out).to_string();
        if text.is_empty() {
            return Err("no answer".into());
        }
        let status = text.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        Ok((status, text.split("\r\n\r\n").nth(1).unwrap_or("").to_string()))
    }

    #[test]
    fn only_the_openings_token_without_origin_at_its_own_address() {
        let ca = new_ca_for_loopback_tests().unwrap();
        let (chain, key) = leaf(&ca, &[Ipv4Addr::LOCALHOST], 15).unwrap();
        let fake = Arc::new(Fake { refused: AtomicUsize::new(0) });
        let l = listen(&[Ipv4Addr::LOCALHOST], 0, tls_config(chain, key).unwrap(), fake.clone()).unwrap();
        let addr = l.addrs[0];
        let host = format!("Host: {addr}");
        let cfg = client(&ca);
        let post = |extra: &str, body: &str| {
            ask(cfg.clone(), addr, format!("POST /mcp HTTP/1.1\r\n{host}\r\nContent-Length: {}\r\n{extra}", body.len()).trim_end(), body)
        };
        assert_eq!(post("Authorization: Bearer hk_good", "{\"a\":1}").unwrap(), (200, json!({ "echo": "{\"a\":1}" }).to_string()));
        assert_eq!(post("Authorization: Bearer hk_other", "{}").unwrap().0, 403, "a token not of this opening");
        assert_eq!(post("", "{}").unwrap().0, 403, "no token");
        assert_eq!(post("Authorization: Bearer hk_good\r\nOrigin: https://evil.example", "{}").unwrap().0, 403, "a web page");
        assert_eq!(fake.refused.load(Ordering::SeqCst), 2);
        let other_host =
            ask(cfg.clone(), addr, "POST /mcp HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer hk_good\r\nContent-Length: 2", "{}");
        assert_eq!(other_host.unwrap().0, 403, "a Host that isn't the address");
        let get = ask(cfg.clone(), addr, &format!("GET /mcp HTTP/1.1\r\n{host}\r\nAuthorization: Bearer hk_good"), "");
        assert_eq!(get.unwrap().0, 405);
        let elsewhere = ask(cfg.clone(), addr, &format!("GET /.well-known/oauth-authorization-server HTTP/1.1\r\n{host}"), "");
        assert_eq!(elsewhere.unwrap().0, 404);
        let chunked = ask(
            cfg.clone(),
            addr,
            &format!("POST /mcp HTTP/1.1\r\n{host}\r\nAuthorization: Bearer hk_good\r\nTransfer-Encoding: chunked"),
            "0\r\n\r\n",
        );
        assert_eq!(chunked.unwrap().0, 411);
        let big = ask(
            cfg.clone(),
            addr,
            &format!("POST /mcp HTTP/1.1\r\n{host}\r\nAuthorization: Bearer hk_good\r\nContent-Length: 2000000"),
            "",
        );
        assert_eq!(big.unwrap().0, 413);
        // another CA: the client refuses the phone
        assert!(ask(client(&new_ca().unwrap()), addr, &format!("POST /mcp HTTP/1.1\r\n{host}\r\nContent-Length: 0"), "").is_err());
        l.stop();
        // stopped means closed: the port is free again at once
        drop(TcpListener::bind(addr).expect("the port is free after stop"));
    }

    /// Waits until the server closes `c` (EOF or reset), up to `max`; how long it took
    fn closed_within(c: &mut TcpStream, max: Duration, mut tick: impl FnMut(&mut TcpStream)) -> Option<Duration> {
        let t0 = Instant::now();
        c.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        while t0.elapsed() < max {
            tick(c);
            let mut b = [0u8; 64];
            match c.read(&mut b) {
                Ok(0) => return Some(t0.elapsed()),
                Ok(_) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => return Some(t0.elapsed()),
            }
        }
        None
    }

    #[test]
    fn a_slow_sender_is_cut_off_and_stop_cuts_everyone() {
        let ca = new_ca_for_loopback_tests().unwrap();
        let (chain, key) = leaf(&ca, &[Ipv4Addr::LOCALHOST], 15).unwrap();
        let l =
            listen(&[Ipv4Addr::LOCALHOST], 0, tls_config(chain, key).unwrap(), Arc::new(Fake { refused: AtomicUsize::new(0) })).unwrap();
        let addr = l.addrs[0];
        // a real ClientHello, a byte at a time: every single read is short, the whole isn't
        let name = rustls::pki_types::ServerName::IpAddress(addr.ip().into());
        let mut hello = Vec::new();
        rustls::ClientConnection::new(client(&ca), name).unwrap().write_tls(&mut hello).unwrap();
        let mut slow = TcpStream::connect(addr).unwrap();
        let mut sent = 0;
        let took = closed_within(&mut slow, Duration::from_secs(9), |c| {
            if sent < hello.len() {
                let _ = c.write_all(&hello[sent..sent + 1]);
                sent += 1;
            }
        });
        assert!(sent < hello.len(), "the hello must outlast the deadline");
        // closed by the deadline, not by a parse error
        assert!(
            took.is_some_and(|t| t > HEAD_WITHIN - Duration::from_secs(1) && t < HEAD_WITHIN + Duration::from_secs(2)),
            "closed after {took:?}"
        );
        // a connection still open when stopped is cut off at once
        let mut idle = TcpStream::connect(addr).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        l.stop();
        assert!(closed_within(&mut idle, Duration::from_secs(1), |_| {}).is_some());
    }

    #[test]
    fn the_ca_vouches_for_private_addresses_only() {
        use rustls::client::danger::ServerCertVerifier;
        let ca = new_ca().unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(pem_der(&ca.cert_pem).unwrap())).unwrap();
        let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots),
            Arc::new(rustls::crypto::ring::default_provider()),
        )
        .build()
        .unwrap();
        let check = |ip: Ipv4Addr| {
            let (chain, _) = leaf(&ca, &[ip], 15).unwrap();
            let name = rustls::pki_types::ServerName::IpAddress(IpAddr::V4(ip).into());
            verifier.verify_server_cert(&chain[0], &chain[1..], &name, &[], rustls::pki_types::UnixTime::now()).is_ok()
        };
        assert!(check(Ipv4Addr::new(192, 168, 1, 23)));
        assert!(check(Ipv4Addr::new(10, 0, 0, 5)));
        // a public address, signed by the same CA: refused by its name constraints
        assert!(!check(Ipv4Addr::new(8, 8, 8, 8)));
        // nor the computer's own loopback or link-local services
        assert!(!check(Ipv4Addr::LOCALHOST) && !check(Ipv4Addr::new(169, 254, 1, 1)));
        // and any site's name: a leaf for bank.example from this CA is refused too
        let ca_key = KeyPair::from_pem(&ca.key_pem).unwrap();
        let issuer = Issuer::new(ca_params(false), ca_key);
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let named = CertificateParams::new(vec!["bank.example".to_string()]).unwrap().signed_by(&key, &issuer).unwrap();
        let name = rustls::pki_types::ServerName::try_from("bank.example").unwrap();
        assert!(verifier.verify_server_cert(named.der(), &[], &name, &[], rustls::pki_types::UnixTime::now()).is_err());
        assert_eq!(fingerprint(&ca).unwrap().len(), 32 * 3 - 1);
    }
}
