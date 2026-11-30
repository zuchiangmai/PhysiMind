// A power bike test (KICKR BIKE SHIFT) at the bike, as the web's bike-self.tsx and bike-flow.ts: the bike's live
// readings (bike.live, public), start and end a test (bike.start, bike.stop), then follow it (bike.check) until its
// ride is stored here. The rules of what the page shows are bikePage, as the web's bike-model.ts.
import { useCallback, useEffect, useRef, useState } from "react";
import { op, OpError } from "./api";
import { clock } from "./format";
import { locale, t } from "./i18n";
import { usePage } from "./page";
import { go } from "./router";
import { Btn, Heading, Loading } from "./ui";

/** A test is warned about its heart rate strap after this long without a beat; the backend ends it at 60 s */
const HR_WARN_MS = 15_000;
/** A test of this person's is shown as ended for this long after it ends; after that the page is ready for the next one */
const ENDED_SHOWN_MS = 30 * 60_000;
const LIVE_MS = 1_000;
const POLL_MS = 3_000;
const BACKOFF_MS = [3_000, 6_000, 12_000, 30_000];

type BikeState = { state: "available" | "in_use" | "unavailable"; detail: string | null; since: number | null; open: number };
type BikeSample = { at: number; power: number | null; cadence: number | null; speed: number | null; distance: number | null; hr: number | null };
type Live = { connected: boolean; state: BikeState | null; sample: BikeSample | null };
type Session = { id: string; state: "open" | "closed"; from: number; to: number | null; reason: string | null; result: "pending" | "ready" | "empty" | null };
type Checked = { session: Session | null; taken: number; bad: number; stuck: boolean };

/** The test as the page treats it: a ride the feed has but that couldn't be stored yet is still being put together */
const sessionOf = (r: Checked): Session | null => (r.session && r.stuck && r.session.result === "ready" ? { ...r.session, result: "pending" } : r.session);
type Readiness = "ready" | "no_hr" | "no_bike" | "down" | "waiting";

export function readinessOf(state: BikeState | null, sample: BikeSample | null): Readiness {
  if (!state) return "waiting";
  if (state.detail === "no_heartbeat") return "down";
  if (state.detail === "no_bike") return "no_bike";
  if (state.state === "unavailable") return "down";
  if (state.detail === "no_hr" || (sample !== null && sample.hr === null)) return "no_hr";
  return "ready";
}

/** Whether to keep asking: the test is open, or closed with its ride still being put together */
const following = (s: Session) => s.state === "open" || s.result === "pending" || s.result === null;

type Phase = "idle" | "riding" | "sorting" | "saved" | "empty";

export function bikePage(p: { readiness: Readiness; mine: Session | null; lastHr: number | null; refused: boolean; now: number }) {
  const m = p.mine;
  const ended = m && m.state === "closed" ? (m.to ?? m.from) : null;
  const shown = m && (m.state === "open" || (ended !== null && p.now - ended < ENDED_SHOWN_MS)) ? m : null;
  const phase: Phase = !shown ? "idle" : shown.state === "open" ? "riding" : shown.result === "ready" ? "saved" : shown.result === "empty" ? "empty" : "sorting";
  const before = phase !== "riding";
  const hint = before && p.readiness !== "ready" ? p.readiness : before && p.refused ? "not_ready" : null;
  return {
    phase,
    canStart: before && p.readiness === "ready",
    hint,
    hrWarn: phase === "riding" && p.now - Math.max(p.lastHr ?? 0, shown?.from ?? 0) >= HR_WARN_MS,
    elapsed: shown ? Math.max(0, (shown.state === "open" ? p.now : (shown.to ?? p.now)) - shown.from) : 0,
    reason: shown && shown.state === "closed" ? shown.reason : null,
  };
}

const hintText = (h: string) =>
  ({
    no_hr: t("Put on the heart rate strap (electrodes wet, the right way round)."),
    no_bike: t("Pedal a few strokes to wake the bike."),
    down: t("The bike is offline for now: please ask the staff for help."),
    not_ready: t("The bike or the heart rate strap isn't ready yet. Try again shortly."),
  })[h] ?? t("Connecting to the bike…");

const reasonText = (r: string | null) =>
  ({
    idle: t("No pedalling for 60 seconds: the test ended on its own."),
    offline: t("The bike lost its connection: the test ended on its own."),
    max: t("The test reached 2 hours and ended on its own."),
    no_hr: t("No heart rate for 60 seconds: the test ended on its own."),
  })[r ?? ""] ?? t("The test has ended.");

const shown = (v: number | null | undefined, digits = 0) => (v === null || v === undefined ? "–" : v.toLocaleString(locale(), { maximumFractionDigits: digits }));

function LiveFigures({ sample }: { sample: BikeSample | null }) {
  const s = sample;
  const fig = (label: string, value: string, unit: string) => (
    <div className="min-w-0 rounded-2xl bg-black/[0.04] px-4 py-3 dark:bg-white/[0.06]">
      <dt className="text-[13px] text-black/55 dark:text-white/55">{label}</dt>
      <dd className="whitespace-nowrap text-[13px] text-black/55 dark:text-white/55">
        <b className="text-[32px] font-semibold leading-tight text-black tabular-nums dark:text-white">{value}</b> {unit}
      </dd>
    </div>
  );
  return (
    <dl className="my-4 grid grid-cols-2 gap-2.5 sm:grid-cols-4">
      {fig(t("Power"), shown(s?.power), "W")}
      {fig(t("Cadence"), shown(s?.cadence), t("rpm"))}
      {fig(t("Heart rate"), shown(s?.hr), t("bpm"))}
      {fig(t("Speed"), shown(s?.speed === null || s?.speed === undefined ? null : s.speed * 3.6, 1), "km/h")}
    </dl>
  );
}

const note = "mb-4 max-w-prose text-[15px] text-black/55 dark:text-white/55";
const alert = "mb-4 text-[15px] text-brand-red";
const box = "mb-4 rounded-2xl bg-amber-500/15 px-4 py-3 text-[15px]";

export function BikeSelf({ device, name, errText }: { device: string; name: string; errText: (e: unknown) => string }) {
  const [live, setLive] = useState<Live>({ connected: false, state: null, sample: null });
  const [mine, setMine] = useState<Session | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [lastHr, setLastHr] = useState<number | null>(null);
  const [refused, setRefused] = useState(false);
  const [err, setErr] = useState<string>();
  const [watch, setWatch] = useState(0);
  const [now, setNow] = useState(() => Date.now());
  const [pending, setPending] = useState<"start" | "end" | null>(null);
  const alive = useRef(true);
  const { active } = usePage();

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  // the bike's live readings, every second while this page is on top and visible
  useEffect(() => {
    if (!active) return;
    let stop = false;
    let seen: number | null = null;
    const ask = () => {
      if (document.hidden) return;
      op<Live>("bike.live", { device }).then(
        (l) => {
          if (stop) return;
          setLive(l);
          // a heart rate in a new second (an old one asked again doesn't put off the strap warning)
          if (l.connected && l.sample && l.sample.at !== seen) {
            seen = l.sample.at;
            if (l.sample.hr != null) setLastHr(Date.now());
          }
        },
        () => !stop && setLive((l) => ({ ...l, connected: false })),
      );
    };
    ask();
    const i = setInterval(ask, LIVE_MS);
    return () => {
      stop = true;
      clearInterval(i);
    };
  }, [device, active]);

  const onChecked = useCallback((r: Checked) => {
    if (!alive.current) return;
    setMine(sessionOf(r));
  }, []);

  // the test this device last started on the bike, if any (a failure here is quiet, as on the web: the page still
  // offers a new test)
  useEffect(() => {
    let stop = false;
    op<Checked>("bike.check", { device }).then(
      (r) => {
        if (stop) return;
        onChecked(r);
        const s = sessionOf(r);
        if (s && following(s)) setWatch((n) => n + 1);
      },
      () => {},
    ).finally(() => !stop && alive.current && setLoaded(true));
    return () => {
      stop = true;
    };
  }, [device, onChecked]);

  // follow the test: every 3 s while it moves, backing off after errors; while this page is on top and visible
  useEffect(() => {
    if (watch === 0 || !active) return;
    let stop = false;
    let asking = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let errors = 0;
    const tick = async () => {
      timer = undefined;
      if (stop || asking || document.hidden) return;
      asking = true;
      try {
        const r = await op<Checked>("bike.check", { device });
        if (stop) return;
        errors = 0;
        onChecked(r);
        const s = sessionOf(r);
        if (s && following(s)) timer = setTimeout(() => void tick(), POLL_MS);
      } catch {
        if (stop) return;
        timer = setTimeout(() => void tick(), BACKOFF_MS[Math.min(errors++, BACKOFF_MS.length - 1)]);
      } finally {
        asking = false;
      }
    };
    const visible = () => {
      if (!document.hidden && !timer && !asking) void tick();
    };
    document.addEventListener("visibilitychange", visible);
    void tick();
    return () => {
      stop = true;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", visible);
    };
  }, [watch, device, active, onChecked]);

  const riding = mine?.state === "open";
  useEffect(() => {
    if (!riding) return;
    const i = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(i);
  }, [riding]);

  const page = bikePage({ readiness: live.connected ? readinessOf(live.state, live.sample) : "waiting", mine, lastHr, refused, now: riding ? now : Date.now() });

  const act = async (which: "start" | "end", f: () => Promise<void>) => {
    if (pending) return;
    setPending(which);
    setErr(undefined);
    try {
      await f();
    } catch (e) {
      if (!alive.current) return;
      if (e instanceof OpError && e.code === "not_ready") setRefused(true);
      else setErr(errText(e));
    } finally {
      if (alive.current) setPending(null);
    }
  };
  const begin = () =>
    act("start", async () => {
      setRefused(false);
      const r = await op<{ session: string }>("bike.start", { device });
      if (!alive.current) return;
      const at = Date.now();
      setNow(at);
      setLastHr(null);
      setMine({ id: r.session, state: "open", from: at, to: null, reason: null, result: null });
      setWatch((n) => n + 1);
    });
  const end = () =>
    act("end", async () => {
      await op("bike.stop", { device });
      if (alive.current) setWatch((n) => n + 1);
    });

  return (
    <section className="[&_h3]:mt-6">
      <Heading>{t("Power bike")}</Heading>
      <p className="text-[15px] text-black/55 dark:text-white/55">{name}</p>
      <LiveFigures sample={live.connected ? live.sample : null} />
      {!loaded ? (
        <Loading label={t("Opening…")} />
      ) : page.phase === "riding" ? (
        <div className={box} aria-live="polite">
          <p className="my-2 text-center text-[44px] font-semibold tabular-nums" role="timer">
            {clock(page.elapsed)}
          </p>
          {page.hrWarn ? (
            <p className="mb-3 font-semibold" role="alert">
              {t("No heart rate received: check the strap (electrodes wet, the right way round).")}
            </p>
          ) : (
            <p className="mb-3">{t("When you're done, tap End the test.")}</p>
          )}
          {err && <p className={alert}>{err}</p>}
          <Btn type="button" primary disabled={!!pending} onClick={() => void end()}>
            {pending === "end" ? t("Ending…") : t("End the test")}
          </Btn>
        </div>
      ) : (
        <>
          {page.phase === "sorting" && (
            <div className={box} role="status">
              <p className="font-semibold">{t("Putting the data together…")}</p>
              <p className="text-[13px] text-black/55 dark:text-white/55">{reasonText(page.reason)}</p>
            </div>
          )}
          {page.phase === "saved" && (
            <div className={box} role="status">
              <p className="font-semibold">{t("This {{time}} ride is stored on this device.", { time: clock(page.elapsed) })}</p>
              {page.reason && page.reason !== "user" && <p className="text-[13px] text-black/55 dark:text-white/55">{reasonText(page.reason)}</p>}
              <div className="mt-3">
                <Btn type="button" onClick={() => go("report/bike")}>
                  {t("Show the rides")}
                </Btn>
              </div>
            </div>
          )}
          {page.phase === "empty" && (
            <div className={box} role="status">
              <p className="font-semibold">{t("No ride data was recorded this time.")}</p>
              <p className="text-[13px] text-black/55 dark:text-white/55">{reasonText(page.reason)}</p>
            </div>
          )}
          {page.hint && <p className={page.hint === "waiting" ? note : alert}>{hintText(page.hint)}</p>}
          {err && <p className={alert}>{err}</p>}
          {!page.hint && !err && page.phase === "idle" && <p className={note}>{t("The bike and the heart rate strap are ready: you can start.")}</p>}
          <Btn type="button" primary disabled={!!pending || !page.canStart || page.phase === "sorting"} onClick={() => void begin()}>
            {pending === "start" ? t("Starting…") : t("Start the test")}
          </Btn>
        </>
      )}
    </section>
  );
}
