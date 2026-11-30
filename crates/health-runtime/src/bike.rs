//! A power bike's public live readings (GET /h/1/bike/<id>/live, server-sent events): one stream per bike, held by
//! a thread while the app keeps asking (`bike.live`, about once a second), and closed some seconds after it stops
//! (the page left, the app in the background). The page reads the latest state and second from here; events
//! would not do, since the desktop shell forwards them without their data. Readings are never logged.

use health_api::account::Backend;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A stream nobody asked about for this long is closed
const IDLE: Duration = Duration::from_secs(10);
/// Before opening it again after it broke (the backend's `retry`), and after `slow`
const RETRY: Duration = Duration::from_secs(3);
const SLOW: Duration = Duration::from_secs(30);
/// Bikes followed at once (the backend allows 30 streams per address)
const MAX_BIKES: usize = 4;
/// A stream with no line for this long is taken as dead (the server sends one at least every 15 s): a connection
/// left half-open by a sleeping laptop or a network change would otherwise block its read for good
const SILENT: Duration = Duration::from_secs(45);

#[derive(Default)]
struct Live {
    connected: bool,
    state: Option<Value>,
    sample: Option<Value>,
    asked: Option<Instant>,
    /// When the stream last gave a line (or was opened)
    heard: Option<Instant>,
    /// Replaced after it went silent: its thread stops at its next line, if one ever comes
    dropped: bool,
}

impl Live {
    fn idle(&self) -> bool {
        self.dropped || self.asked.is_none_or(|a| a.elapsed() > IDLE)
    }
    fn silent(&self) -> bool {
        self.heard.is_some_and(|h| h.elapsed() > SILENT)
    }
}

#[derive(Default)]
pub struct Bikes {
    live: Mutex<HashMap<String, Arc<Mutex<Live>>>>,
}

fn valid(device: &str) -> bool {
    (1..=64).contains(&device.len()) && device.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Bikes {
    /// `{connected, state, sample}` for the bike, opening its stream (with `make`) if it isn't open.
    pub fn read(self: &Arc<Self>, device: &str, make: impl FnOnce() -> Box<dyn Backend>) -> Value {
        if !valid(device) {
            return json!({ "connected": false, "state": null, "sample": null });
        }
        let mut all = lock(&self.live);
        if let Some(old) = all.get(device).filter(|l| lock(l).silent()) {
            lock(old).dropped = true;
            all.remove(device);
        }
        let l = match all.get(device) {
            Some(l) => l.clone(),
            None if all.len() >= MAX_BIKES => return json!({ "connected": false, "state": null, "sample": null }),
            None => {
                let l = Arc::new(Mutex::new(Live { asked: Some(Instant::now()), ..Live::default() }));
                all.insert(device.to_string(), l.clone());
                let (me, d, backend, held) = (self.clone(), device.to_string(), make(), l.clone());
                let spawned =
                    std::thread::Builder::new().name("health-bike-live".into()).spawn(move || me.follow(&d, backend.as_ref(), &held));
                if spawned.is_err() {
                    all.remove(device);
                }
                l
            }
        };
        drop(all);
        let mut l = lock(&l);
        l.asked = Some(Instant::now());
        json!({ "connected": l.connected, "state": l.state, "sample": if l.connected { l.sample.clone() } else { None } })
    }

    fn follow(&self, device: &str, backend: &dyn Backend, l: &Arc<Mutex<Live>>) {
        let path = format!("/h/1/bike/{device}/live");
        let mut wait = Duration::ZERO;
        loop {
            let since = Instant::now();
            while since.elapsed() < wait && !lock(l).idle() {
                std::thread::sleep(Duration::from_millis(250));
            }
            {
                // leave the map under its lock, so a reader either finds this stream still followed or opens a new one
                let mut all = lock(&self.live);
                if lock(l).idle() {
                    if all.get(device).is_some_and(|x| Arc::ptr_eq(x, l)) {
                        all.remove(device);
                    }
                    return;
                }
            }
            lock(l).heard = Some(Instant::now());
            let r = backend.stream(&path, &mut |event, data| {
                let mut s = lock(l);
                if s.idle() {
                    return false;
                }
                s.heard = Some(Instant::now());
                let v = serde_json::from_str::<Value>(data).unwrap_or(Value::Null);
                match event {
                    "state" => {
                        if let Some(x) = health_api::bike_state(&v) {
                            s.state = Some(x);
                            s.connected = true;
                        }
                    }
                    "sample" => {
                        if let Some(x) = health_api::bike_sample(&v) {
                            s.sample = Some(x);
                            s.connected = true;
                        }
                    }
                    _ => {}
                }
                true
            });
            {
                let mut s = lock(l);
                s.connected = false;
                s.heard = None;
            }
            wait = match r.as_ref().map_err(String::as_str) {
                Err("offline") => Duration::from_secs(3600),
                Err("slow") => SLOW,
                _ => RETRY,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use health_api::account::Reply;

    struct Feed;
    impl Backend for Feed {
        fn get(&self, _: &str) -> Reply {
            Err("offline".into())
        }
        fn post(&self, _: &str, _: &str) -> Reply {
            Err("offline".into())
        }
        fn raw(&self, _: &str, _: &str, _: &[(&str, &str)], _: &str) -> std::result::Result<(u16, Value), String> {
            Err("offline".into())
        }
        fn stream(&self, path: &str, on: &mut dyn FnMut(&str, &str) -> bool) -> std::result::Result<(), String> {
            assert_eq!(path, "/h/1/bike/kickr-01/live");
            on("state", r#"{"state":"available","detail":"idle","since":1,"open":0}"#);
            on("sample", r#"{"at":2000,"power":150,"cadence":80,"speed":8.5,"distance":12,"hr":120}"#);
            on("sample", "not json");
            // stay open while followed
            while on("", "") {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        }
    }

    #[test]
    fn replaces_a_stream_gone_silent() {
        let b = Arc::new(Bikes::default());
        let old = Arc::new(Mutex::new(Live {
            connected: true,
            asked: Some(Instant::now()),
            heard: Instant::now().checked_sub(SILENT + Duration::from_secs(1)),
            ..Live::default()
        }));
        lock(&b.live).insert("kickr-01".into(), old.clone());
        let v = b.read("kickr-01", || Box::new(Feed));
        assert_eq!(v["connected"], false);
        assert!(lock(&old).dropped);
        assert!(!Arc::ptr_eq(lock(&b.live).get("kickr-01").unwrap(), &old));
    }

    #[test]
    fn follows_a_bike_while_asked() {
        let b = Arc::new(Bikes::default());
        assert_eq!(b.read("Bad/id", || Box::new(Feed))["connected"], false);
        let mut v = b.read("kickr-01", || Box::new(Feed));
        for _ in 0..100 {
            if v["connected"] == true {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            v = b.read("kickr-01", || panic!("one stream per bike"));
        }
        assert_eq!(v["state"]["state"], "available");
        assert_eq!(v["sample"]["power"], 150.0);
        assert_eq!(v["sample"]["hr"], 120.0);
    }
}
