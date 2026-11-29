//! A phone's agent interface, the runtime half: an "opening" lets the agents on this network read for a while
//! (an hour at most), through a read-only grant made for it. The listener is health-connect's; every call goes
//! through `Runtime::agent`, so the grant is resolved, enforced and audited as on a computer. An opening ends when
//! its time is up, when the person closes it, and when the data locks; one left by a crash is revoked at the next
//! start. The shell pauses it while the app is in the background and resumes it on return.

use crate::Runtime;
use health_connect::agent as net;
use health_core::access::{GrantSpec, Window, WriteLevel};
use health_core::profile::Profile;
use health_core::vault::AgentCa;
use health_core::{Error, Kind, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

/// The one port it listens on (never another: an address the person copied can't lead elsewhere)
pub const PORT: u16 = 47651;
/// The longest an opening lasts
pub const MAX_MINUTES: i64 = 60;
/// The CA's rules: 3 permits only 10/8, 172.16/12 and 192.168/16, excludes every name, and lasts two years
/// (2 also allowed loopback and link-local and lasted 20 years; 1 didn't exclude names). Older ones are replaced.
const CA_VERSION: u32 = 3;
/// A CA this old is replaced at the next opening, well before it expires
const CA_RENEW_MS: i64 = (health_connect::agent::CA_DAYS - 30) * 86_400_000;

/// What the person chose on the page. Reading only, whatever the page sends: there is no write level here.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenSpec {
    pub groups: Vec<String>,
    #[serde(default)]
    pub detail: bool,
    #[serde(default = "all")]
    pub window: Window,
    #[serde(default)]
    pub reports: bool,
    #[serde(default)]
    pub profile: bool,
    #[serde(default)]
    pub system_health: bool,
    pub minutes: i64,
}

fn all() -> Window {
    Window::All
}

impl OpenSpec {
    pub fn parse(v: &Value) -> Result<OpenSpec> {
        let mut s: OpenSpec = serde_json::from_value(v.clone()).map_err(|e| Error::invalid("bad_request", e.to_string()))?;
        if s.groups.is_empty() {
            return Err(Error::invalid("bad_request", "choose at least one group"));
        }
        s.minutes = s.minutes.clamp(1, MAX_MINUTES);
        Ok(s)
    }

    fn grant(&self, now_ms: i64) -> GrantSpec {
        GrantSpec {
            name: "Agents on this network".into(),
            groups: self.groups.clone(),
            detail: self.detail,
            window: self.window.clone(),
            reports: self.reports,
            write: WriteLevel::None,
            expires_ms: now_ms + self.minutes * 60_000,
            profile: self.profile,
            system_health: self.system_health,
            opening: true,
        }
    }
}

/// The native confirmation's title, text and buttons, made here from what will be opened (never from the page's
/// words). `lang`: the page's language (en, zh-Hans, zh-Hant).
pub fn confirm_text(s: &OpenSpec, lang: &str) -> [String; 4] {
    let zh = lang.starts_with("zh");
    let hant = lang == "zh-Hant" || lang.starts_with("zh-TW") || lang.starts_with("zh-HK");
    let pick = |en: &str, hans: &str, hant_: &str| {
        (if !zh {
            en
        } else if hant {
            hant_
        } else {
            hans
        })
        .to_string()
    };
    let name = |g: &str| match g {
        "body" => pick("body", "身体", "身體"),
        "sleep" => pick("sleep", "睡眠", "睡眠"),
        "cardio" => pick("heart", "心血管", "心血管"),
        "activity" => pick("activity", "运动", "運動"),
        "lab" => pick("lab results", "化验", "化驗"),
        "infectious" => pick("infectious diseases", "传染病", "傳染病"),
        "tumor" => pick("tumour markers", "肿瘤标志物", "腫瘤標誌物"),
        "repro" => pick("reproductive health", "生殖健康", "生殖健康"),
        "custom" => pick("your own items", "自定义项目", "自定義項目"),
        "lab_other" => pick("other lab results", "其他化验", "其他化驗"),
        "derived" => pick("derived results", "推算结果", "推算結果"),
        _ => pick("other", "其他", "其他"),
    };
    let sep = if zh { "、" } else { ", " };
    let mut what: Vec<String> = s.groups.iter().map(|g| name(g)).collect();
    if s.reports {
        what.push(pick("report text", "报告全文", "報告全文"));
    }
    if s.profile {
        what.push(pick("age and sex", "年龄和性别", "年齡和性別"));
    }
    if s.system_health {
        what.push(pick("Apple Health / Health Connect data", "Apple 健康 / Health Connect 的数据", "Apple 健康 / Health Connect 的數據"));
    }
    let what = what.join(sep);
    let detail = if s.detail {
        pick("every reading", "每次读数", "每次讀數")
    } else {
        pick("daily summaries", "每日汇总", "每日匯總")
    };
    let m = s.minutes;
    let text = if !zh {
        format!(
            "For {m} minutes, AI apps on this Wi-Fi that have the token can read: {what} ({detail}). Reading only. \
             An AI app may send what it reads to its cloud model."
        )
    } else if hant {
        format!(
            "在 {m} 分鐘內，同一 Wi-Fi 上持有令牌的 AI 軟件可以讀取：{what}（{detail}）。只讀。AI 軟件可能把讀到的數據發給它的雲端大模型。"
        )
    } else {
        format!(
            "在 {m} 分钟内，同一 Wi-Fi 上持有令牌的 AI 软件可以读取：{what}（{detail}）。只读。AI 软件可能把读到的数据发给它的云端大模型。"
        )
    };
    [
        pick("Let AI apps read?", "允许 AI 软件读取？", "允許 AI 軟件讀取？"),
        text,
        pick("Allow", "允许", "允許"),
        pick("Cancel", "取消", "取消"),
    ]
}

/// The open interface (one at a time)
pub(crate) struct Opening {
    grant_id: i64,
    until_ms: i64,
    ca: net::Ca,
    door: Arc<Door>,
    ips: Vec<Ipv4Addr>,
    tls: net::TlsConfig,
    /// None while paused (the app in the background)
    listener: Option<net::Listener>,
    /// Why the last resume couldn't listen
    error: Option<String>,
    serial: u64,
}

/// What the listener asks: the opening's token (compared in constant time), and the calls through the runtime.
pub(crate) struct Door {
    rt: Weak<Runtime>,
    token: String,
    refused: AtomicU64,
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

impl net::Dispatch for Door {
    fn known(&self, token: &str) -> bool {
        same(token, &self.token)
    }
    fn mcp(&self, token: &str, method: &str, version: Option<&str>, body: &[u8]) -> (u16, Option<Value>) {
        let Some(rt) = self.rt.upgrade() else { return (403, None) };
        let mut run = |op: &str, args: Value| {
            let o = rt.agent(token, op, &args)?;
            let withheld = o.withheld.and_then(|w| serde_json::from_value(w).ok());
            Ok(health_api::Outcome { value: o.value, withheld })
        };
        let out = health_api::mcp::http(method, version, body, health_api::mcp::Reach::ReadOnly, &mut run);
        rt.emit("agent", json!({ "read": true }));
        out
    }
    fn refused(&self) {
        self.refused.fetch_add(1, Ordering::SeqCst);
        if let Some(rt) = self.rt.upgrade() {
            rt.emit("agent", json!({ "refused": true }));
        }
    }
}

fn net_err(e: String) -> Error {
    Error::other("agent_interface", e)
}

/// The CA still to be used: made under the current rules and not close to expiring.
fn current(c: &AgentCa, now_ms: i64) -> bool {
    c.version == CA_VERSION && now_ms - c.made_ms < CA_RENEW_MS
}

/// This device's CA, made the first time, and again when it was made under older rules or is close to expiring
/// (the computer then needs the new certificate). Called under the profile lock.
fn ca(profile: &Profile, now_ms: i64) -> Result<net::Ca> {
    if let Some(c) = profile.vault.load()?.agent_ca.filter(|c| current(c, now_ms)) {
        return Ok(net::Ca { cert_pem: c.cert_pem, key_pem: c.key_pem });
    }
    new_ca(profile, now_ms)
}

/// A new CA in the vault, in place of the last one
fn new_ca(profile: &Profile, now_ms: i64) -> Result<net::Ca> {
    let c = net::new_ca().map_err(net_err)?;
    store_ca(profile, &c, now_ms)?;
    Ok(c)
}

fn store_ca(profile: &Profile, c: &net::Ca, now_ms: i64) -> Result<()> {
    profile.vault.update(|s| {
        s.agent_ca = Some(AgentCa { cert_pem: c.cert_pem.clone(), key_pem: c.key_pem.clone(), version: CA_VERSION, made_ms: now_ms });
        Ok(())
    })
}

/// Openings a crash left behind (still live, made by an opening): revoked when the profile opens.
pub(crate) fn revoke_leftovers(profile: &Profile, now_ms: i64) {
    let Ok(grants) = profile.access.list() else { return };
    for g in grants.into_iter().filter(|g| g.spec.opening && g.revoked_ms.is_none() && g.spec.expires_ms > now_ms) {
        let _ = profile.access.revoke(g.id, now_ms);
    }
}

fn tls_for(ca: &net::Ca, ips: &[Ipv4Addr], minutes: i64) -> Result<net::TlsConfig> {
    let (chain, key) = net::leaf(ca, ips, minutes).map_err(net_err)?;
    net::tls_config(chain, key).map_err(net_err)
}

impl Runtime {
    /// Opens the interface for `spec` (after the shell's native confirmation): a read-only grant, a certificate
    /// for this device's private addresses, the listener. Returns the token (shown once) and how to connect.
    pub fn agent_open(self: &Arc<Self>, spec: &OpenSpec) -> Result<Value> {
        self.open_on(spec, net::private_ipv4())
    }

    fn open_on(self: &Arc<Self>, spec: &OpenSpec, ips: Vec<Ipv4Addr>) -> Result<Value> {
        if ips.is_empty() {
            return Err(Error::new(Kind::Usage, "no_wifi", "connect this phone to Wi-Fi first"));
        }
        let now = (self.platform.now_ms)();
        let p = self.lock_profile();
        let profile = p.as_ref().ok_or_else(|| self.closed_error())?;
        // one at a time: the last one ends here, under the same lock as the new one starts
        self.end_opening(Some(profile));
        let ca = ca(profile, now)?;
        // everything that can fail without a listener comes before the grant
        let fingerprint = net::fingerprint(&ca).map_err(net_err)?;
        let (grant, token) = profile.access.create(&spec.grant(now), now)?;
        let opened = (|| {
            let tls = tls_for(&ca, &ips, spec.minutes)?;
            let door = Arc::new(Door { rt: Arc::downgrade(self), token: token.clone(), refused: AtomicU64::new(0) });
            let listener = net::listen(&ips, PORT, tls.clone(), door.clone()).map_err(net_err)?;
            Ok::<_, Error>((tls, door, listener))
        })();
        let (tls, door, listener) = match opened {
            Ok(x) => x,
            Err(e) => {
                let _ = profile.access.revoke(grant.id, now);
                return Err(e);
            }
        };
        let ca_pem = ca.cert_pem.clone();
        let serial = self.agent_serial.fetch_add(1, Ordering::SeqCst) + 1;
        let until_ms = grant.spec.expires_ms;
        // the app left while the person was confirming: open, but not listening until it is back
        let listener = if self.agent_away.load(Ordering::SeqCst) {
            listener.stop();
            None
        } else {
            Some(listener)
        };
        *self.opening() = Some(Opening { grant_id: grant.id, until_ms, ca, door, ips: ips.clone(), tls, listener, error: None, serial });
        drop(p);
        self.watch_expiry(serial);
        self.emit("agent", json!({ "open": true }));
        Ok(json!({
            "token": token,
            "until_ms": until_ms,
            "urls": ips.iter().map(|ip| format!("https://{ip}:{PORT}/mcp")).collect::<Vec<_>>(),
            "ca_pem": ca_pem,
            "fingerprint": fingerprint,
        }))
    }

    /// Ends the opening, if there is one: stops listening and revokes its grant.
    pub fn agent_close(&self) {
        let p = self.lock_profile();
        self.end_opening(p.as_ref());
    }

    /// Ends the opening with the profile already locked by the caller (`lock()` does it before closing the data).
    pub(crate) fn end_opening(&self, profile: Option<&Profile>) {
        self.end_opening_if(profile, None);
    }

    /// Ends the opening if it is opening `serial` (None: whichever is open).
    fn end_opening_if(&self, profile: Option<&Profile>, serial: Option<u64>) {
        let taken = {
            let mut g = self.opening();
            if serial.is_some_and(|s| g.as_ref().is_some_and(|o| o.serial != s)) { None } else { g.take() }
        };
        let Some(o) = taken else { return };
        if let Some(l) = &o.listener {
            l.stop();
        }
        if let Some(profile) = profile {
            let _ = profile.access.revoke(o.grant_id, (self.platform.now_ms)());
        }
        self.emit("agent", json!({ "open": false }));
    }

    /// A new certificate for this phone (the person thinks the old one went astray): ends an opening, and every
    /// computer set up before needs the new certificate.
    pub fn agent_new_ca(&self) -> Result<Value> {
        let p = self.lock_profile();
        let profile = p.as_ref().ok_or_else(|| self.closed_error())?;
        self.end_opening(Some(profile));
        let c = new_ca(profile, (self.platform.now_ms)())?;
        Ok(json!({ "fingerprint": net::fingerprint(&c).map_err(net_err)? }))
    }

    /// Whether an opening is live (the shell keeps the screen on while it is).
    pub fn agent_is_open(&self) -> bool {
        self.opening().is_some()
    }

    /// The app is in the foreground again (on the UI thread, at once; the resume itself may come later from
    /// another thread, and then only if the app hasn't left again meanwhile).
    pub fn agent_foreground(&self) {
        self.agent_away.store(false, Ordering::SeqCst);
    }

    /// The app went to the background: stop listening, keep the opening (its time keeps running).
    pub fn agent_pause(&self) {
        // marked before the lock: a resume already past this point listens, then is stopped here
        self.agent_away.store(true, Ordering::SeqCst);
        let mut o = self.opening();
        if let Some(l) = o.as_mut().and_then(|o| o.listener.take()) {
            l.stop();
        }
    }

    /// Back in the foreground: listen again, on the addresses the phone has now (a new certificate if they changed).
    pub fn agent_resume(&self) {
        self.expire_opening();
        let mut guard = self.opening();
        let Some(o) = guard.as_mut() else { return };
        if o.listener.is_some() || self.agent_away.load(Ordering::SeqCst) {
            return;
        }
        let ips = net::private_ipv4();
        let left = ((o.until_ms - (self.platform.now_ms)()) / 60_000 + 1).clamp(1, MAX_MINUTES);
        let listened = (|| {
            if ips.is_empty() {
                return Err("no Wi-Fi".to_string());
            }
            if ips != o.ips {
                o.tls = tls_for(&o.ca, &ips, left).map_err(|e| e.detail)?;
                o.ips = ips.clone();
            }
            net::listen(&ips, PORT, o.tls.clone(), o.door.clone())
        })();
        match listened {
            Ok(l) => {
                o.listener = Some(l);
                o.error = None;
            }
            Err(e) => o.error = Some(e),
        }
        drop(guard);
        self.emit("agent", json!({}));
    }

    /// Whether it is open, until when, where, what was turned away and read. Never the token.
    pub fn agent_status(&self) -> Result<Value> {
        self.expire_opening();
        let p = self.lock_profile();
        let profile = p.as_ref().ok_or_else(|| self.closed_error())?;
        let ca = profile.vault.load()?.agent_ca;
        // one made under older rules or close to expiring is replaced at the next opening: no fingerprint for it
        let ca = ca.filter(|c| current(c, (self.platform.now_ms)()));
        let fingerprint = match &ca {
            Some(c) => Some(net::fingerprint(&net::Ca { cert_pem: c.cert_pem.clone(), key_pem: String::new() }).map_err(net_err)?),
            None => None,
        };
        let o = self.opening();
        let mut v = json!({
            "open": o.is_some(),
            "port": PORT,
            "ca_pem": ca.map(|c| c.cert_pem),
            "fingerprint": fingerprint,
        });
        if let Some(o) = o.as_ref() {
            v["until_ms"] = json!(o.until_ms);
            v["paused"] = json!(o.listener.is_none());
            v["error"] = json!(o.error);
            v["urls"] = json!(o.ips.iter().map(|ip| format!("https://{ip}:{PORT}/mcp")).collect::<Vec<_>>());
            v["refused"] = json!(o.door.refused.load(Ordering::SeqCst));
            v["grant_id"] = json!(o.grant_id);
            v["reads"] = serde_json::to_value(profile.access.audit(Some(o.grant_id), 50)?)?;
        }
        Ok(v)
    }

    fn opening(&self) -> std::sync::MutexGuard<'_, Option<Opening>> {
        self.opening.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Closes an opening whose time is up.
    fn expire_opening(&self) {
        let over = self.opening().as_ref().is_some_and(|o| (self.platform.now_ms)() >= o.until_ms);
        if over {
            self.agent_close();
        }
    }

    /// Ends opening `serial` when its time is up (a thread that sleeps; gone once the opening is).
    fn watch_expiry(self: &Arc<Self>, serial: u64) {
        let rt = Arc::downgrade(self);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let Some(rt) = rt.upgrade() else { return };
                let (mine, over) = match rt.opening().as_ref() {
                    Some(o) => (o.serial == serial, (rt.platform.now_ms)() >= o.until_ms),
                    None => (false, false),
                };
                if !mine {
                    return;
                }
                if over {
                    // this opening only: one opened again in the meantime keeps going
                    let p = rt.lock_profile();
                    rt.end_opening_if(p.as_ref(), Some(serial));
                    return;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(v: Value) -> OpenSpec {
        OpenSpec::parse(&v).unwrap()
    }

    #[test]
    fn an_opening_reads_only_for_an_hour_at_most() {
        let s = spec(json!({ "groups": ["body"], "minutes": 600 }));
        assert_eq!(s.minutes, MAX_MINUTES);
        let g = s.grant(1_000);
        assert_eq!(g.write, WriteLevel::None);
        assert_eq!(g.expires_ms, 1_000 + 60 * 60_000);
        assert!(g.opening && !g.system_health);
        // a page can't ask for writing
        assert!(OpenSpec::parse(&json!({ "groups": ["body"], "minutes": 15, "write": "derived" })).is_err());
        assert!(OpenSpec::parse(&json!({ "groups": [], "minutes": 15 })).is_err());
    }

    #[test]
    fn the_confirmation_says_what_and_how_long() {
        let s = spec(json!({ "groups": ["body", "sleep"], "minutes": 15, "system_health": true }));
        let [title, text, ok, _] = confirm_text(&s, "en");
        assert_eq!((title.as_str(), ok.as_str()), ("Let AI apps read?", "Allow"));
        assert!(text.contains("15 minutes") && text.contains("body, sleep") && text.contains("Apple Health") && text.contains("cloud"));
        let [_, text, _, _] = confirm_text(&s, "zh-Hant");
        assert!(text.contains("15 分鐘") && text.contains("身體、睡眠"));
        assert!(confirm_text(&s, "zh-Hans")[1].contains("15 分钟"));
    }

    struct Keys(health_core::keys::MemoryStore);
    impl health_core::keys::KeyStore for Keys {
        fn kind(&self) -> &'static str {
            "memory"
        }
        fn load(&self, id: &str) -> Result<Option<health_core::keys::Key>> {
            self.0.load(id)
        }
        fn store(&self, id: &str, key: &health_core::keys::Key) -> Result<()> {
            self.0.store(id, key)
        }
    }
    impl crate::RootKeys for Keys {
        fn delete(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    /// One HTTPS request to the phone, trusting only its CA: status and JSON body
    fn ask(ca_pem: &str, url: &str, head: &str, body: &str) -> std::result::Result<(u16, Value), String> {
        use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
        use std::io::{Read, Write};
        let addr: std::net::SocketAddr = url.trim_start_matches("https://").trim_end_matches("/mcp").parse().unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(ca_pem.as_bytes()).unwrap()).unwrap();
        let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let conn = rustls::ClientConnection::new(Arc::new(cfg), ServerName::IpAddress(addr.ip().into())).unwrap();
        let mut t = rustls::StreamOwned::new(conn, std::net::TcpStream::connect(addr).map_err(|e| e.to_string())?);
        let req = format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n{head}\r\n\r\n{body}", body.len());
        t.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        let _ = t.read_to_end(&mut out);
        let text = String::from_utf8_lossy(&out).to_string();
        let status = text.split(' ').nth(1).and_then(|s| s.parse().ok()).ok_or("no answer")?;
        let json = text.split("\r\n\r\n").nth(1).and_then(|b| serde_json::from_str(b).ok()).unwrap_or(Value::Null);
        Ok((status, json))
    }

    #[test]
    fn agents_read_through_an_opening_until_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let mut platform = crate::Platform::system(dir.path().into(), Box::new(Keys(Default::default())), None);
        platform.offline = true;
        let rt = Runtime::new(platform, |_, _| {});
        rt.owner("runtime.init", &Value::Null, crate::Opts::default()).unwrap();
        // the tests listen on 127.0.0.1, which a real CA doesn't allow
        {
            let p = rt.lock_profile();
            store_ca(p.as_ref().unwrap(), &net::new_ca_for_loopback_tests().unwrap(), (rt.platform.now_ms)()).unwrap();
        }
        let opened = rt.open_on(&spec(json!({ "groups": ["body"], "minutes": 15 })), vec![Ipv4Addr::LOCALHOST]).unwrap();
        let (token, ca_pem, url) =
            (opened["token"].as_str().unwrap(), opened["ca_pem"].as_str().unwrap(), opened["urls"][0].as_str().unwrap().to_string());
        let auth = format!("Authorization: Bearer {token}");
        let rpc =
            |id: i64, method: &str, params: Value| json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();

        // reading tools only
        let (status, list) = ask(ca_pem, &url, &auth, &rpc(1, "tools/list", json!({}))).unwrap();
        assert_eq!(status, 200);
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"whoami") && !names.contains(&"derived_write") && !names.contains(&"review_propose"));
        let (_, me) = ask(ca_pem, &url, &auth, &rpc(2, "tools/call", json!({ "name": "whoami" }))).unwrap();
        assert_eq!(me["result"]["isError"], false, "{me}");
        // a write, named anyway: refused by the grant
        let (_, w) = ask(ca_pem, &url, &auth, &rpc(3, "tools/call", json!({ "name": "review_propose", "arguments": {} }))).unwrap();
        assert_eq!(w["result"]["isError"], true);
        // a wrong token is turned away and counted
        assert_eq!(ask(ca_pem, &url, "Authorization: Bearer hk_nope", &rpc(4, "ping", json!({}))).unwrap().0, 403);
        let st = rt.agent_status().unwrap();
        assert_eq!((st["open"].clone(), st["refused"].clone()), (json!(true), json!(1)));
        assert!(st["reads"].as_array().unwrap().len() >= 2, "{st}");
        assert!(st.get("token").is_none());

        // paused: not listening; resumed: the same address again
        rt.agent_pause();
        assert!(ask(ca_pem, &url, &auth, &rpc(5, "ping", json!({}))).is_err());
        let st = rt.agent_status().unwrap();
        assert_eq!(st["paused"], true);
        // a resume that comes late, after the app left again, doesn't listen
        rt.agent_resume();
        assert_eq!(rt.agent_status().unwrap()["paused"], true);
        // a page can't make a grant that passes for an opening
        let forged = json!({ "name": "x", "groups": ["body"], "detail": false, "window": "all", "reports": false, "write": "none", "expires_ms": i64::MAX, "opening": true });
        assert!(rt.owner("grant.create", &forged, crate::Opts::default()).is_err());
        // a second opening ends the first (its grant revoked) before it starts
        rt.agent_foreground();
        let first = rt.agent_status().unwrap()["grant_id"].as_i64().unwrap();
        rt.open_on(&spec(json!({ "groups": ["sleep"], "minutes": 15 })), vec![Ipv4Addr::LOCALHOST]).unwrap();
        let grants = rt.owner("grant.list", &json!({}), crate::Opts::default()).unwrap().value;
        assert!(grants.as_array().unwrap().iter().find(|g| g["id"] == first).unwrap()["revoked_ms"].is_i64());
        assert!(rt.agent_is_open());
        // a new certificate ends the opening and changes the fingerprint
        let before = rt.agent_status().unwrap()["fingerprint"].clone();
        let renewed = rt.agent_new_ca().unwrap();
        assert!(!rt.agent_is_open() && renewed["fingerprint"] != before);
        assert_eq!(rt.agent_status().unwrap()["fingerprint"], renewed["fingerprint"]);

        // the data locks: the opening ends and its grant is revoked
        rt.lock();
        rt.unlock(None).unwrap();
        assert_eq!(rt.agent_status().unwrap()["open"], false);
        let grants = rt.owner("grant.list", &json!({}), crate::Opts::default()).unwrap().value;
        assert!(grants[0]["revoked_ms"].is_i64(), "{grants}");
    }

    #[test]
    fn a_grant_sees_its_window_and_is_told_what_lies_outside() {
        let dir = tempfile::tempdir().unwrap();
        let mut platform = crate::Platform::system(dir.path().into(), Box::new(Keys(Default::default())), None);
        platform.offline = true;
        let now = (platform.now_ms)();
        let rt = Runtime::new(platform, |_, _| {});
        let o = crate::Opts::default;
        rt.owner("runtime.init", &Value::Null, o()).unwrap();
        let day = 86_400_000;
        // a weight 100 days ago (manual) and one 30 days ago
        let enter = |at: i64, v: f64| {
            let e = json!({ "entries": [{ "metric": "loinc:29463-7", "value": v, "unit": "kg", "at": { "ms": at, "tz_min": 0 } }] });
            rt.owner("manual.enter", &e, o()).unwrap();
        };
        enter(now - 100 * day, 80.0);
        enter(now - 30 * day, 79.0);
        let grant = |window: Value| {
            let g = json!({ "name": "t", "groups": ["body"], "detail": true, "window": window, "reports": false, "write": "none", "expires_ms": now + day });
            rt.owner("grant.create", &g, o()).unwrap().value
        };
        // the last 7 days: no source has data in it, though there are older ones
        let week = grant(json!({ "last_days": 7 }));
        let tok = week["token"].as_str().unwrap();
        assert_eq!(rt.agent(tok, "source.list", &json!({})).unwrap().value, json!([]));
        let w = rt.agent(tok, "daily.query", &json!({ "metric": "loinc:29463-7" })).unwrap().withheld.unwrap();
        assert_eq!((w["earlier_data"].clone(), w["later_data"].clone()), (json!(true), json!(false)));
        // a range that ends 60 days ago: the reading after it is said to exist, not shown
        let old = grant(json!({ "range": { "from_ms": now - 120 * day, "to_ms": now - 60 * day } }));
        let w = rt.agent(old["token"].as_str().unwrap(), "daily.query", &json!({ "metric": "loinc:29463-7" })).unwrap().withheld.unwrap();
        assert_eq!((w["earlier_data"].clone(), w["later_data"].clone()), (json!(false), json!(true)));
        // a revoked grant's token is refused, and the refusal is recorded against it
        rt.owner("grant.revoke", &json!({ "id": week["id"] }), o()).unwrap();
        assert!(rt.agent(tok, "whoami", &json!({})).is_err());
        let log = rt.owner("audit.list", &json!({ "grant_id": week["id"] }), o()).unwrap().value;
        assert_eq!((log[0]["op"].clone(), log[0]["denied"].clone()), (json!("whoami"), json!(true)), "{log}");
    }

    #[test]
    fn an_opening_a_crash_left_is_revoked_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let keys = health_core::keys::MemoryStore(Default::default());
        let profile = Profile::init(dir.path(), crate::PROFILE, &keys).unwrap();
        let now = 1_000_000;
        let (left, _) = profile.access.create(&spec(json!({ "groups": ["body"], "minutes": 15 })).grant(now), now).unwrap();
        let mut desk = spec(json!({ "groups": ["body"], "minutes": 15 })).grant(now);
        desk.opening = false;
        let (kept, _) = profile.access.create(&desk, now).unwrap();
        revoke_leftovers(&profile, now + 1);
        let list = profile.access.list().unwrap();
        assert!(list.iter().find(|g| g.id == left.id).unwrap().revoked_ms.is_some());
        assert!(list.iter().find(|g| g.id == kept.id).unwrap().revoked_ms.is_none(), "a computer's grant stays");
    }

    #[test]
    fn tokens_compare_whole() {
        assert!(same("hk_ab", "hk_ab"));
        assert!(!same("hk_ab", "hk_ac") && !same("hk_ab", "hk_a") && !same("", "hk"));
    }
}
