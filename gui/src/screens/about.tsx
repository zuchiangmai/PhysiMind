import { useEffect, useState } from "react";
import { clearData, isAndroid, isMobile, OpError } from "../api";
import { t } from "../i18n";
import { go as nav } from "../router";
import { Btn, Group, Heading, Icon, Problem, Row, Screen, Sheet, WebLink } from "../ui";
import LINKS from "../links.json";

/** Every sentence matches what the app does (checked 2026-11-29); change the page when any of it changes:
 *  - the profile is one SQLCipher file, its key in the keychain / Keystore (or from the passphrase on a computer);
 *    phones keep the data directory out of iCloud / Android backup and device transfer (docs/shells.md, D15);
 *  - OCR runs here, its models downloaded once from Hugging Face and GitHub (health-ocr components);
 *  - results are sealed to the account's key; the seca PDF is plain on the backend under a random name; the backend
 *    keeps which devices were used when (as on the web); the identity code registers the account's inbox key;
 *  - VALD ForceDecks: birth month (as its 1st), sex and a random id reach VALD's cloud, no name (as the web says);
 *  - WHOOP goes through the backend's relay, not kept;
 *  - linking hands the account over with a scanned code; LAN sync is direct and encrypted, the relay sees sealed
 *    signalling only;
 *  - Apple Health / Health Connect: read only once connected, by one device, kept like other data; the lab's body
 *    composition written back; hidden from agents unless a grant allows it (decisions 117–124);
 *  - agents only through grants, every call audited: a computer's MCP; on a phone, the agents on its Wi-Fi while the
 *    person opens access (an hour at most, reading only);
 *  - the update check (Android) asks GitHub only when tapped; nothing else is sent. */
function Privacy() {
  const here = isMobile ? t("this device") : t("this computer");
  const sections: [string, string[]][] = [
    [
      t("Where your data is"),
      [
        isMobile
          ? t("Your health data is kept in one encrypted file on this device. Its key is in the device's secure storage (Keychain or Keystore) and never leaves it.")
          : t("Your health data is kept in one encrypted file on this computer. Its key is in your system keychain, or comes from your passphrase if you set one."),
        isMobile
          ? t("Nothing is uploaded to a cloud, and the data stays out of the phone's own backups (iCloud, Google) and transfers to a new phone: its key couldn't follow it. To keep a copy, save a backup in Backup, encrypted with a password you choose.")
          : t("Nothing is uploaded to a cloud. If this computer is lost or the data deleted, it can't be recovered: save a backup now and then in Backup, encrypted with a password you choose."),
        t("Lab reports are read entirely on {{here}}; photos and PDFs aren't uploaded. The first use downloads the recognition models from Hugging Face and GitHub.", { here }),
        // a computer has no scanner
        ...(isMobile ? [t("Scanning a code uses the camera on {{here}} only, to read the code; no picture is kept.", { here })] : []),
      ],
    ],
    ...(isMobile
      ? ([
          [
            isAndroid ? "Health Connect" : t("Apple Health"),
            [
              t("PhysiMind reads {{store}} only after you connect it, and keeps what it reads with your other data, encrypted on this device. One of your devices reads it; the others get the data by syncing.", { store: isAndroid ? "Health Connect" : t("Apple Health") }),
              t("It adds the body composition measured in the lab to {{store}}. Disconnecting stops reading and writing; what was read and written stays. To take back the access itself, use the system's Settings.", { store: isAndroid ? "Health Connect" : t("Apple Health") }),
            ],
          ],
        ] as [string, string[]][])
      : []),
    [
      t("Your other devices"),
      [
        t("Connecting another device of yours hands your health account over with a code one device shows and the other scans."),
        t("Local network sync sends data directly between your own devices on the same network, encrypted. The health service only passes on sealed connection details: it can't read them or tell whose they are."),
      ],
    ],
    [
      t("What passes through the health service"),
      [
        t("Showing your identity code registers your account's public key with the health service, so labs and service desks can send results to you. It never sees your health data."),
        t("Lab results arrive encrypted (some PDF files aren't, but random file names keep others from finding them), and only your devices can open them. The lab records the devices and dates you used, for its staff to see."),
        t("When you test on VALD ForceDecks, VALD's cloud receives your birth month (recorded as its 1st), your sex and a random number, not your name."),
        t("When WHOOP is connected, its data passes through the health service on its way here and isn't kept."),
      ],
    ],
    [
      t("Who else can read it"),
      [
        isMobile
          ? t("AI apps on the same Wi-Fi can read your health data only while you open Agent access (an hour at most), only what you chose there, and never change it. Every read is recorded there.")
          : t("AI assistants (MCP) read your health data only within the access you grant in Agent access, and every read is recorded there."),
        isMobile
          ? t("Data from {{store}}, and results worked out from it, are kept from AI assistants unless you allow it for them.", { store: isAndroid ? "Health Connect" : t("Apple Health") })
          : t("Data from Apple Health or Health Connect, and results worked out from it, are kept from AI assistants unless you allow it for them."),
        isAndroid
          ? t("Nothing else is sent anywhere. Check for updates asks GitHub for the latest version only when you tap it, and sends nothing about you.")
          : t("Nothing else is sent anywhere."),
      ],
    ],
  ];
  return (
    <>
      {sections.map(([title, lines]) => (
        <section key={title} aria-label={title}>
          <h3 className="mt-6 mb-2 px-4 text-[13px] font-semibold text-black/55 dark:text-white/55">{title}</h3>
          <Group>
            {lines.map((line) => (
              <li key={line} className="flex items-center gap-3 px-4 py-3">
                <span className="me-auto grid min-w-0 gap-px">{line}</span>
              </li>
            ))}
          </Group>
        </section>
      ))}
    </>
  );
}

type LicenseEntry = { name: string; versions: string[]; license: string; url?: string };

/** The main components by hand, with the copyright lines from their own license files (checked 2026-11-24); the
 *  full list is generated (scripts/gen-licenses.ts). License texts, copyright lines and the LOINC notice stay in
 *  English, as written. */
const MAIN_COMPONENTS: { name: string; license: string; by: string; url: string }[] = LINKS.components;

/** The attribution the LOINC license asks for, verbatim (as the web shows it). */
const LOINC_NOTICE =
  "This product includes all or a portion of the LOINC® table, LOINC panels and forms file, LOINC document ontology file, and/or LOINC hierarchies file, or is derived from one or more of the foregoing, subject to a license from Regenstrief Institute, Inc. LOINC is a registered United States trademark of Regenstrief Institute, Inc. Full license: https://loinc.org/license/";

function Licenses() {
  const [all, setAll] = useState<{ crates: LicenseEntry[]; npm: LicenseEntry[]; texts: Record<string, string> }>();
  useEffect(() => {
    import("../licenses.json").then((m) => setAll(m.default as typeof all));
  }, []);
  const list = (items: LicenseEntry[]) => (
    <ul className="mb-3 columns-2 gap-6 text-xs [&_li]:break-inside-avoid [&_li]:py-0.5">
      {items.map((c) => (
        <li key={c.name}>
          {c.url ? <WebLink url={c.url} label={c.name} /> : c.name} <span className="text-[13px] text-black/55 dark:text-white/55">{c.versions.join(", ")}</span>{" "}
          <span className="text-[13px] text-black/55 dark:text-white/55 font-mono text-[13px] break-all">{c.license}</span>
        </li>
      ))}
    </ul>
  );
  return (
    <>
      <p className="mb-5 max-w-prose text-[15px] text-black/55 dark:text-white/55">{t("PhysiMind is open-source software under the MIT License. It uses these open-source components and data, with thanks to their authors.")}</p>
      <Group aria-label={t("Components")}>
        {MAIN_COMPONENTS.map((c) => (
          <li key={c.name} className="flex items-center gap-3 px-4 py-3">
            <span className="me-auto grid min-w-0 gap-px">
              <strong>
                <WebLink url={c.url} label={c.name} />
              </strong>
              <span className="text-[13px] text-black/55 dark:text-white/55">{c.by}</span>
            </span>
            <span className="inline-block rounded-full bg-black/5 px-2 py-0.5 text-xs whitespace-nowrap text-black/60 dark:bg-white/10 dark:text-white/60">{c.license}</span>
          </li>
        ))}
      </Group>
      <h3 className="mt-6 mb-2 px-4 text-[13px] font-semibold text-black/55 dark:text-white/55">LOINC</h3>
      <p className="text-[13px] text-black/55 dark:text-white/55 mb-5 leading-snug">{LOINC_NOTICE}</p>
      {all && (
        <>
          <h3 className="mt-6 mb-2 px-4 text-[13px] font-semibold text-black/55 dark:text-white/55">{t("All components")}</h3>
          <details className="mb-2 [&_summary]:cursor-pointer [&_summary]:py-1.5 [&_pre]:max-h-96 [&_pre]:overflow-auto [&_pre]:text-xs [&_pre]:leading-snug [&_pre]:whitespace-pre-wrap [&_pre]:text-black/55">
            <summary className="select-none cursor-pointer py-1.5">{t("{{count}} Rust crates", { count: all.crates.length })}</summary>
            {list(all.crates)}
          </details>
          <details className="mb-2 [&_summary]:cursor-pointer [&_summary]:py-1.5 [&_pre]:max-h-96 [&_pre]:overflow-auto [&_pre]:text-xs [&_pre]:leading-snug [&_pre]:whitespace-pre-wrap [&_pre]:text-black/55">
            <summary className="select-none cursor-pointer py-1.5">{t("{{count}} JavaScript packages", { count: all.npm.length })}</summary>
            {list(all.npm)}
          </details>
          <h3 className="mt-6 mb-2 px-4 text-[13px] font-semibold text-black/55 dark:text-white/55">{t("License texts")}</h3>
          {Object.entries(all.texts).map(([name, text]) => (
            <details key={name} className="mb-2 [&_summary]:cursor-pointer [&_summary]:py-1.5 [&_pre]:max-h-96 [&_pre]:overflow-auto [&_pre]:text-xs [&_pre]:leading-snug [&_pre]:whitespace-pre-wrap [&_pre]:text-black/55">
              <summary className="select-none cursor-pointer py-1.5">{name}</summary>
              <pre className="overflow-x-auto rounded-xl bg-black/5 p-3 font-mono text-xs whitespace-pre-wrap break-all dark:bg-white/10">{text}</pre>
            </details>
          ))}
          <p className="text-[13px] text-black/55 dark:text-white/55">
            {t("Other licenses named above:")}{" "}
            {LINKS.licenses.map((l, i) => (
              <span key={l.name}>
                {i > 0 && ", "}
                <WebLink url={l.url} label={l.name} />
              </span>
            ))}
          </p>
        </>
      )}
    </>
  );
}

/** About (as the web's 更多 › 关于): the version, privacy and open-source licenses. */
export function About({ version, want }: { version?: string; want?: string }) {
  const view = want === "privacy" || want === "licenses" ? want : undefined;
  const setView = (v: "privacy" | "licenses") => nav(`about/${v}`);
  if (view) return <Screen title={view === "privacy" ? t("Privacy") : t("Open-source licenses")}>{view === "privacy" ? <Privacy /> : <Licenses />}</Screen>;
  return (
    <section className="mx-auto w-full max-w-3xl">
      <Heading>{t("About")}</Heading>
      <p className="mb-5 max-w-prose text-[15px] text-black/55 dark:text-white/55">{version ? t("PhysiMind {{version}}", { version }) : "PhysiMind"}</p>
      <Group>
        <Row icon={<Icon k="shield" />} label={t("Privacy")} onClick={() => setView("privacy")} />
        <Row icon={<Icon k="scale" />} label={t("Open-source licenses")} onClick={() => setView("licenses")} />
      </Group>
    </section>
  );
}

// ---- VALD ForceDecks (as the web's fd-report.tsx; grouping and the best jump come from the core, labs.rs) ----------

/** The confirm word for "Clear data": the same in every language (the owner's choice, as on the web). */
const CLEAR_WORD = "DELETE";

/** "Clear data" (as the web's): a quiet red text button on its own line; the confirm form opens in a sheet. Works
 *  when the database no longer opens too (the shell stops the core and deletes the files without opening them). */
export function ClearDataRow() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <p className="mt-5">
        <Btn type="button" link danger onClick={() => setOpen(true)}>
          {t("Clear data")}
        </Btn>
      </p>
      {open && (
        <Sheet label={t("Clear data")} close={() => setOpen(false)}>
          <ClearData cancel={() => setOpen(false)} />
        </Sheet>
      )}
    </>
  );
}

function ClearData({ cancel }: { cancel: () => void }) {
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string>();
  const [done, setDone] = useState(false);
  const ok = typed.trim().toUpperCase() === CLEAR_WORD;
  const run = async () => {
    if (!ok || busy) return;
    setBusy(true);
    setErr(undefined);
    try {
      await clearData(typed);
      setDone(true);
      // settings kept in this window go too: a fresh install
      try {
        localStorage.clear();
      } catch {}
      setTimeout(() => location.reload(), 600);
    } catch (e) {
      setErr(
        e instanceof OpError && e.code === "busy"
          ? t("Health data is in use by another program (such as a connected AI assistant). Quit it, then try again.")
          : t("Couldn't clear the data"),
      );
      setBusy(false);
    }
  };
  return (
    <section className="[&_h3]:mt-6">
      <Heading>{t("Clear data")}</Heading>
      <form
        className="flex flex-col gap-3"
        aria-busy={busy}
        onSubmit={(e) => {
          e.preventDefault();
          run();
        }}
      >
        <p className="text-amber-600">
          {t("This deletes all Health data on this device: every record, your health account and identity code, links to other devices, and settings. This can't be undone.")}
        </p>
        <p className="text-[13px] text-black/55 dark:text-white/55">
          {t("To keep your data, save a backup first. Data on your other devices isn't affected; to sync again, link them again.")}
        </p>
        <label className="flex flex-col gap-1.5 text-[13px] text-black/60 dark:text-white/60">
          {t("Type “{{words}}” to confirm", { words: CLEAR_WORD })}
          <input className="w-full rounded-xl bg-black/5 px-3 py-2.5 text-base text-black outline-none focus:ring-2 focus:ring-primary dark:bg-white/10 dark:text-white" value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" autoCapitalize="characters" spellCheck={false} disabled={busy || done} />
        </label>
        <Problem text={err} />
        {done ? (
          <p className="mb-4 rounded-2xl bg-amber-500/15 px-4 py-3 text-[15px]" role="status">
            {t("Cleared. Reloading…")}
          </p>
        ) : (
          <div className="mt-3 flex flex-col gap-2 sm:flex-row sm:flex-wrap sm:items-center">
            <Btn type="button" disabled={busy} onClick={cancel}>
              {t("Cancel")}
            </Btn>
            <Btn type="submit" danger disabled={!ok || busy}>
              {busy ? t("Clearing…") : t("Clear data")}
            </Btn>
          </div>
        )}
      </form>
    </section>
  );
}
