//! Lab device results read as measurements, not loose rows (as the web's db/handlers.ts `bodyScans` / `fdTrials` and
//! fd-model.ts):
//! - seca mBCA Pro: one body composition measurement = a lab source's values at one `start_ms` that include `x:seca/`.
//! - VALD ForceDecks: one jump = a lab source's `x:fd/<test>/` values at one `start_ms`; jumps of the same device
//!   and test no more than 15 minutes apart are one time on the plates (the result carries no session id); its best
//!   jump has the highest key figure (CMJ: jump height by impulse-momentum), the earlier one on a tie, the last
//!   jump when none has it.
//!
//! - Power bike (KICKR, code table v1): one ride = a lab source's `x:bike/session` span; its summary values sit at the
//!   span's start, its one-a-second values (`x:bike/*_1s`) within the span.
//!
//! Reads go through `v_observation`, so corrections apply. Owner only (the UI's report pages).

use crate::db::Db;
use crate::error::Result;
use crate::value::Value;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// Two jumps this close (same device, same test) are one time on the plates.
pub const GAP_MS: i64 = 15 * 60_000;

/// The figure a test's best jump is picked by, per test (the code's middle part).
pub fn key_of(test: &str) -> Option<&'static str> {
    match test {
        "cmj" => Some("x:fd/cmj/jump_height_imp_mom"),
        _ => None,
    }
}

/// Where the home page shows a measure (the web's model.ts category): ForceDecks has its own card.
pub fn category_of(code: &str) -> &'static str {
    if code.starts_with("x:fd/") {
        "force"
    } else if code.starts_with("x:bike/") {
        "bike"
    } else {
        crate::catalog::group_of(code)
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
pub struct Measurement {
    pub start_ms: i64,
    pub tz_min: i64,
    /// The lab device (its source's external id)
    pub device: String,
    /// Metric code → value
    pub values: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
pub struct FdSession {
    pub device: String,
    /// The test, lower case (the code's middle part): `cmj`
    pub test: String,
    /// The jumps, oldest first
    pub trials: Vec<Measurement>,
    /// Index into `trials` of the best jump
    pub best: usize,
}

/// A lab source's values at one time, for the codes matching `like`, grouped by (source, time, `split`), newest first.
fn measurements(c: &Db, like: &str, whole: bool, split: &dyn Fn(&str) -> String) -> Result<Vec<(String, Measurement)>> {
    // whole: every value at a time that has one matching code (seca's report holds a few LOINC codes too)
    let sql = if whole {
        "SELECT o.source_id, o.start_ms, o.tz_min, s.external_id, m.code, o.value
           FROM v_observation o JOIN metric m ON m.id = o.metric_id JOIN source s ON s.id = o.source_id
          WHERE s.connector = 'lab'
            AND (o.source_id, o.start_ms) IN (SELECT o2.source_id, o2.start_ms FROM v_observation o2
                                               WHERE o2.metric_id IN (SELECT id FROM metric WHERE code LIKE ?1))
          ORDER BY o.start_ms DESC, o.source_id"
    } else {
        "SELECT o.source_id, o.start_ms, o.tz_min, s.external_id, m.code, o.value
           FROM v_observation o JOIN metric m ON m.id = o.metric_id JOIN source s ON s.id = o.source_id
          WHERE s.connector = 'lab' AND o.metric_id IN (SELECT id FROM metric WHERE code LIKE ?1)
          ORDER BY o.start_ms DESC, o.source_id"
    };
    let mut st = c.prepare(sql)?;
    let mut rows = st.query([like])?;
    let mut out: Vec<(String, Measurement)> = Vec::new();
    let mut at: HashMap<(i64, i64, String), usize> = HashMap::new();
    while let Some(r) = rows.next()? {
        let (source, start_ms, tz_min, device, code, value): (i64, i64, i64, String, String, Value) =
            (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?);
        let part = split(&code);
        let i = *at.entry((source, start_ms, part.clone())).or_insert_with(|| {
            out.push((part, Measurement { start_ms, tz_min, device, values: BTreeMap::new() }));
            out.len() - 1
        });
        out[i].1.values.insert(code, value);
    }
    Ok(out)
}

/// seca body composition measurements, newest first.
pub fn body_scans(c: &Db) -> Result<Vec<Measurement>> {
    Ok(measurements(c, "x:seca/%", true, &|_| String::new())?.into_iter().map(|(_, m)| m).collect())
}

/// ForceDecks jumps, newest first, with their test.
pub fn fd_trials(c: &Db) -> Result<Vec<(String, Measurement)>> {
    measurements(c, "x:fd/%", false, &|code| code.split('/').nth(1).unwrap_or_default().to_string())
}

fn figure(m: &Measurement, code: &str) -> Option<f64> {
    match m.values.get(code)? {
        Value::Int(i) => Some(*i as f64),
        Value::Real(r) if r.is_finite() => Some(*r),
        _ => None,
    }
}

/// The best jump's index: the highest key figure, the earlier one on a tie; the last jump when none has it.
pub fn best_of(trials: &[Measurement], test: &str) -> usize {
    let mut best: Option<(usize, f64)> = None;
    if let Some(key) = key_of(test) {
        for (i, t) in trials.iter().enumerate() {
            if let Some(v) = figure(t, key)
                && best.is_none_or(|(_, top)| v > top)
            {
                best = Some((i, v));
            }
        }
    }
    best.map_or(trials.len().saturating_sub(1), |(i, _)| i)
}

/// Jumps grouped into times on the plates, newest first.
pub fn sessions_of(trials: Vec<(String, Measurement)>, gap: i64) -> Vec<FdSession> {
    let mut by_kind: BTreeMap<(String, String), Vec<Measurement>> = BTreeMap::new();
    for (test, m) in trials {
        by_kind.entry((m.device.clone(), test)).or_default().push(m);
    }
    let mut out = Vec::new();
    for ((device, test), mut list) in by_kind {
        list.sort_by_key(|m| m.start_ms);
        let mut cur: Vec<Measurement> = Vec::new();
        let close = |cur: &mut Vec<Measurement>, out: &mut Vec<FdSession>| {
            if !cur.is_empty() {
                let trials = std::mem::take(cur);
                out.push(FdSession { device: device.clone(), test: test.clone(), best: best_of(&trials, &test), trials });
            }
        };
        for m in list {
            if cur.last().is_some_and(|l| m.start_ms - l.start_ms > gap) {
                close(&mut cur, &mut out);
            }
            cur.push(m);
        }
        close(&mut cur, &mut out);
    }
    out.sort_by(|a, b| b.trials[0].start_ms.cmp(&a.trials[0].start_ms));
    out
}

/// ForceDecks times on the plates, newest first.
pub fn fd_sessions(c: &Db) -> Result<Vec<FdSession>> {
    Ok(sessions_of(fd_trials(c)?, GAP_MS))
}

/// The power bike's ride sessions: the span, and every reading in it, are a lab source's.
const SESSION: &str = "x:bike/session";
/// Normalized power's rolling window (seconds, one sample each)
const NP_WINDOW: usize = 30;

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
pub struct BikeRide {
    /// The bike (its source's external id)
    pub device: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub tz_min: i64,
    /// The summary codes at the start (`x:bike/power_avg`, …) → value
    pub values: BTreeMap<String, Value>,
    /// Normalized power (W), from the ride's power a second; none under 30 seconds of it
    pub np: Option<f64>,
}

/// Normalized power: the fourth root of the mean fourth power of the 30-second rolling average, the window ending at
/// each sample from the 30th on (samples in time order, one a second). None with fewer than 30 samples. The window is
/// 30 samples, not 30 seconds: a second without power isn't filled (the bike reports every second).
pub fn normalized_power(power: &[f64]) -> Option<f64> {
    if power.len() < NP_WINDOW {
        return None;
    }
    let mut sum: f64 = power[..NP_WINDOW].iter().sum();
    let mut acc = (sum / NP_WINDOW as f64).powi(4);
    for i in NP_WINDOW..power.len() {
        sum += power[i] - power[i - NP_WINDOW];
        acc += (sum / NP_WINDOW as f64).powi(4);
    }
    Some((acc / (power.len() - NP_WINDOW + 1) as f64).powf(0.25))
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Real(r) if r.is_finite() => Some(*r),
        _ => None,
    }
}

/// One measure of a ride, a second at a time: (start_ms, value), oldest first. A ride's seconds lie in [start, end):
/// a ride starting where another ended doesn't take its first second.
fn series_of(c: &Db, source: i64, code: &str, from: i64, to: i64) -> Result<Vec<(i64, f64)>> {
    let mut st = c.prepare_cached(
        "SELECT o.start_ms, o.value FROM v_observation o
          WHERE o.source_id = ?1 AND o.metric_id = (SELECT id FROM metric WHERE code = ?2) AND o.start_ms >= ?3 AND o.start_ms < ?4
          ORDER BY o.start_ms",
    )?;
    let rows = st.query_map(rusqlite::params![source, code, from, to], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Value>(1)?)))?;
    let mut out = Vec::new();
    for r in rows {
        let (t, v) = r?;
        if let Some(x) = number(&v) {
            out.push((t, x));
        }
    }
    Ok(out)
}

/// A ride's span on its bike
struct Session {
    source: i64,
    device: String,
    start_ms: i64,
    end_ms: i64,
    tz_min: i64,
}

/// The rides' sessions, newest first.
fn sessions(c: &Db) -> Result<Vec<Session>> {
    let mut st = c.prepare(
        "SELECT o.source_id, s.external_id, o.start_ms, o.end_ms, o.tz_min
           FROM v_observation o JOIN source s ON s.id = o.source_id
          WHERE s.connector = 'lab' AND o.metric_id = (SELECT id FROM metric WHERE code = ?1) AND o.end_ms IS NOT NULL
          ORDER BY o.start_ms DESC, o.source_id",
    )?;
    let rows = st.query_map([SESSION], |r| {
        Ok(Session { source: r.get(0)?, device: r.get(1)?, start_ms: r.get(2)?, end_ms: r.get(3)?, tz_min: r.get(4)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Power bike rides, newest first, with their summary values and normalized power.
pub fn bike_rides(c: &Db) -> Result<Vec<BikeRide>> {
    let mut out = Vec::new();
    let mut st = c.prepare_cached(
        // the measures named first (a primary key search per measure), never a scan of every row joined to its name
        "SELECT m.code, o.value FROM v_observation o JOIN metric m ON m.id = o.metric_id
          WHERE o.source_id = ?1 AND o.start_ms = ?2
            AND o.metric_id IN (SELECT id FROM metric WHERE code LIKE 'x:bike/%' AND code NOT LIKE '%\\_1s' ESCAPE '\\' AND code <> ?3)",
    )?;
    for Session { source, device, start_ms, end_ms, tz_min } in sessions(c)? {
        let values = st
            .query_map(rusqlite::params![source, start_ms, SESSION], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Value>(1)?)))?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        let power: Vec<f64> = series_of(c, source, "x:bike/power_1s", start_ms, end_ms)?.into_iter().map(|(_, v)| v).collect();
        out.push(BikeRide { device, start_ms, end_ms, tz_min, values, np: normalized_power(&power) });
    }
    Ok(out)
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, schemars::JsonSchema)]
pub struct BikeSeries {
    /// [start_ms, W], oldest first
    pub power: Vec<(i64, f64)>,
    /// [start_ms, /min]
    pub cadence: Vec<(i64, f64)>,
    /// [start_ms, /min]; seconds without a signal are absent
    pub hr: Vec<(i64, f64)>,
}

/// One ride's values a second (the bike `device`'s ride starting at `start_ms`); not found when there is no such ride.
pub fn bike_series(c: &Db, device: &str, start_ms: i64) -> Result<BikeSeries> {
    let Some(Session { source, end_ms, .. }) = sessions(c)?.into_iter().find(|s| s.device == device && s.start_ms == start_ms) else {
        return Err(crate::error::Error::not_found("no_ride", format!("{device} {start_ms}")));
    };
    Ok(BikeSeries {
        power: series_of(c, source, "x:bike/power_1s", start_ms, end_ms)?,
        cadence: series_of(c, source, "x:bike/cadence_1s", start_ms, end_ms)?,
        hr: series_of(c, source, "x:bike/hr_1s", start_ms, end_ms)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jump(device: &str, at_min: i64, height: Option<f64>) -> (String, Measurement) {
        let mut values = BTreeMap::new();
        if let Some(h) = height {
            values.insert("x:fd/cmj/jump_height_imp_mom".into(), Value::Real(h));
        }
        values.insert("x:fd/cmj/peak_power".into(), Value::Int(3000));
        ("cmj".into(), Measurement { start_ms: at_min * 60_000, tz_min: 480, device: device.into(), values })
    }

    #[test]
    fn jumps_15_minutes_apart_are_one_session_and_the_highest_is_best() {
        let s = sessions_of(
            vec![jump("fd1", 0, Some(30.0)), jump("fd1", 5, Some(34.5)), jump("fd1", 20, Some(33.0)), jump("fd1", 200, Some(29.0))],
            GAP_MS,
        );
        assert_eq!(s.len(), 2, "200 min later is another time on the plates");
        assert_eq!(s[1].trials.len(), 4 - 1);
        assert_eq!((s[1].best, s[0].best), (1, 0));
        // newest first
        assert!(s[0].trials[0].start_ms > s[1].trials[0].start_ms);
    }

    #[test]
    fn a_tie_keeps_the_earlier_jump_none_with_the_figure_takes_the_last_and_devices_stay_apart() {
        let s = sessions_of(vec![jump("fd1", 0, Some(31.0)), jump("fd1", 1, Some(31.0))], GAP_MS);
        assert_eq!(s[0].best, 0);
        let s = sessions_of(vec![jump("fd1", 0, None), jump("fd1", 1, None), jump("fd1", 2, None)], GAP_MS);
        assert_eq!(s[0].best, 2);
        let s = sessions_of(vec![jump("fd1", 0, Some(1.0)), jump("fd2", 1, Some(1.0))], GAP_MS);
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn categories() {
        assert_eq!(category_of("x:fd/cmj/peak_power"), "force");
        assert_eq!(category_of("x:bike/power_avg"), "bike");
        assert_eq!(category_of("loinc:2345-7"), crate::catalog::group_of("loinc:2345-7"));
    }

    #[test]
    fn normalized_power_needs_30_seconds_and_weights_surges() {
        assert_eq!(normalized_power(&[200.0; 29]), None);
        assert!((normalized_power(&[200.0; 30]).unwrap() - 200.0).abs() < 1e-9);
        // steady 150 W against 100/200 W in one-minute blocks: the same average, a higher NP
        let blocks: Vec<f64> = (0..600).map(|i| if (i / 60) % 2 == 0 { 100.0 } else { 200.0 }).collect();
        assert!(normalized_power(&blocks).unwrap() > 155.0);
        assert!((normalized_power(&[150.0; 600]).unwrap() - 150.0).abs() < 1e-9);
    }
}
