//! Shared result fixtures (`tests/fixtures/ingest/`, made by the web's `test/fixtures/ingest/make-*.ts`): each case
//! ingests the named result documents in order into a fresh database and expects the web's outcome for each, the rows
//! each code wrote, some values, and points that must be absent. The web runs the same files.

use health_core::Value;
use health_core::db::{Db, one};
use health_core::keys::MemoryStore;
use health_core::profile::Profile;
use health_core::result::{Outcome, ingest};
use serde::Deserialize;
use serde_json::{Map, Value as Json};
use std::collections::BTreeMap;
use std::path::Path;

const NOW: i64 = 1_795_176_000_000;

#[derive(Deserialize)]
struct File {
    docs: BTreeMap<String, Map<String, Json>>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    docs: Vec<String>,
    outcomes: Vec<String>,
    written: u64,
    rows: BTreeMap<String, i64>,
    values: Vec<Point>,
    missing: Vec<Point>,
}

#[derive(Deserialize)]
struct Point {
    code: String,
    t: i64,
    #[serde(default)]
    v: Option<Json>,
    #[serde(default)]
    end: Option<i64>,
}

fn outcome(o: Outcome) -> &'static str {
    match o {
        Outcome::Saved => "saved",
        Outcome::Seen => "seen",
        Outcome::Review => "review",
    }
}

/// The value at (code, t) through v_observation, with its end
fn point(c: &Db, code: &str, t: i64) -> Option<(Value, Option<i64>)> {
    c.query_row(
        "SELECT o.value, o.end_ms FROM v_observation o JOIN metric m ON m.id = o.metric_id WHERE m.code = ? AND o.start_ms = ?",
        rusqlite::params![code, t],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .ok()
}

fn same(got: &Value, want: &Option<Json>) -> bool {
    match (got, want) {
        (Value::Null, None | Some(Json::Null)) => true,
        (Value::Int(i), Some(Json::Number(n))) => n.as_f64() == Some(*i as f64),
        (Value::Real(r), Some(Json::Number(n))) => n.as_f64() == Some(*r),
        (Value::Text(s), Some(Json::String(w))) => s == w,
        _ => false,
    }
}

fn run(file: &File, case: &Case) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let p = Profile::init(dir.path(), "a", &MemoryStore::default()).unwrap();
    let mut written = 0;
    for (name, want) in case.docs.iter().zip(&case.outcomes) {
        let doc = file.docs.get(name).ok_or(format!("no doc {name}"))?;
        let r = ingest(&p.db, doc, NOW).map_err(|e| format!("{name}: {e}"))?;
        if outcome(r.outcome) != want {
            return Err(format!("{name}: {} instead of {want}", outcome(r.outcome)));
        }
        written += r.written;
    }
    if written != case.written {
        return Err(format!("written {written} instead of {}", case.written));
    }
    let mut st = p.db.prepare("SELECT m.code, count(*) FROM v_observation o JOIN metric m ON m.id = o.metric_id GROUP BY m.code").unwrap();
    let rows: BTreeMap<String, i64> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
    if rows != case.rows {
        return Err(format!("rows {rows:?}\n  instead of {:?}", case.rows));
    }
    for v in &case.values {
        let (got, end) = point(&p.db, &v.code, v.t).ok_or(format!("no {} at {}", v.code, v.t))?;
        if !same(&got, &v.v) || end != v.end {
            return Err(format!("{} at {}: {got:?} to {end:?} instead of {:?} to {:?}", v.code, v.t, v.v, v.end));
        }
    }
    for m in &case.missing {
        if point(&p.db, &m.code, m.t).is_some() {
            return Err(format!("{} at {} should be absent", m.code, m.t));
        }
    }
    // a result put in review keeps no rows (checked above) but its import is there to confirm
    let imports: i64 = one(&p.db, "SELECT count(*) FROM import", []).unwrap().unwrap_or(0);
    if imports != 1 {
        return Err(format!("{imports} imports instead of 1"));
    }
    Ok(())
}

#[test]
fn shared_ingest_fixtures() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ingest");
    let mut failed = Vec::new();
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let path = e.unwrap().path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let file: File = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for case in &file.cases {
            n += 1;
            if let Err(e) = run(&file, case) {
                failed.push(format!("{}: {}: {e}", path.file_name().unwrap().to_string_lossy(), case.name));
            }
        }
    }
    assert!(n > 0, "no cases in {}", dir.display());
    assert!(failed.is_empty(), "{} case(s) failed:\n{}", failed.len(), failed.join("\n"));
}

/// The ride, read back as the dashboard and its report read it: one ride with its summary, normalized power from its
/// power a second (worked out independently from the file: 162.5739… W), and its curves.
#[test]
fn the_ride_reads_back_whole() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ingest/bike-ride.json");
    let file: File = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let p = Profile::init(dir.path(), "a", &MemoryStore::default()).unwrap();
    ingest(&p.db, &file.docs["ride"], NOW).unwrap();
    let rides = health_core::labs::bike_rides(&p.db).unwrap();
    assert_eq!(rides.len(), 1);
    let r = &rides[0];
    assert_eq!((r.device.as_str(), r.start_ms, r.end_ms), ("kickr-01", 1_793_498_400_000, 1_793_499_000_000));
    let codes: Vec<&str> = r.values.keys().map(String::as_str).collect();
    assert_eq!(
        codes,
        ["x:bike/cadence_avg", "x:bike/distance", "x:bike/hr_avg", "x:bike/hr_max", "x:bike/power_avg", "x:bike/power_max", "x:bike/work"],
        "the summary only: no session, nothing a second"
    );
    assert_eq!(r.values["x:bike/power_avg"], Value::Real(160.7));
    assert!((r.np.unwrap() - 162.573_918_540_926_57).abs() < 1e-9, "{:?}", r.np);
    let s = health_core::labs::bike_series(&p.db, "kickr-01", r.start_ms).unwrap();
    assert_eq!((s.power.len(), s.cadence.len(), s.hr.len()), (600, 600, 585));
    assert!(s.power.windows(2).all(|w| w[0].0 < w[1].0), "oldest first");
    assert!(health_core::labs::bike_series(&p.db, "kickr-01", r.start_ms + 1).is_err());
}
