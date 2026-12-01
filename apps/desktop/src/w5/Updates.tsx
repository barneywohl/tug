/**
 * F10-3 · Updates detail. Frames: convergence w1w_updates_detail (W1-UPD-1),
 * w2_u1_mechanism + w1w_updates_available (W2-U1).
 *
 * The signed-updater candidate offers installation for a live check whose feed
 * is installable. A cached "newer" result is rechecked quietly when this screen
 * opens (update-walk-0263 F1), so the first view offers Install, not only the
 * website; while that recheck runs, the card says so. Native
 * installation independently authenticates the feed and verifies the package.
 *
 * DA-15: `Check for updates now` shows `Checking for updates…` + the quiet
 * duration line while the real check runs, and always resolves — to the
 * up-to-date line, the W2-U1 card, or N-W5-6.
 */
import { useEffect, useRef, useState } from "react";
import { W5 } from "../lib/locks-w2w5";
import { api, type Prefs, type UpdateCheckView } from "../lib/bridge";
import { relTime } from "../lib/format";
import { RELEASE_FEED_LIVE, SIGNED_UPDATER } from "../lib/convergence";
import { InstallUpdate } from "./InstallUpdate";

/** SemVer precedence, matching the native updater, including prereleases. */
export function newerThan(a: string, b: string): boolean {
  const parse = (v: string) => {
    const m = /^v?(0|[1-9]\d*)(?:\.(0|[1-9]\d*))?(?:\.(0|[1-9]\d*))?(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/.exec(v);
    if (!m) return null;
    const core = [m[1], m[2] ?? "0", m[3] ?? "0"].map(Number);
    const pre = m[4]?.split(".") ?? [];
    if (core.some(x => !Number.isSafeInteger(x)) || pre.some(x => /^0\d+$/.test(x))) return null;
    return { core, pre };
  };
  const pa = parse(a), pb = parse(b);
  if (!pa || !pb) return false;
  for (let i = 0; i < 3; i++) if (pa.core[i] !== pb.core[i]) return pa.core[i] > pb.core[i];
  if (!pa.pre.length || !pb.pre.length) return !pa.pre.length && !!pb.pre.length;
  for (let i = 0; i < Math.max(pa.pre.length, pb.pre.length); i++) {
    const x = pa.pre[i], y = pb.pre[i];
    if (x === undefined || y === undefined) return x !== undefined;
    if (x === y) continue;
    const nx = /^\d+$/.test(x), ny = /^\d+$/.test(y);
    if (nx && ny) return x.length !== y.length ? x.length > y.length : x > y;
    if (nx !== ny) return !nx;
    return x > y;
  }
  return false;
}

/** The real "newer version" fact, from this session's check or the daily check's stored result. */
export function availableUpdate(check: UpdateCheckView | null, prefs: Prefs | null, bundleVersion: string | null): { version: string; url: string | null; whatsNew: string | null; installable: boolean } | null {
  if (check?.outcome?.kind === "available" && bundleVersion && newerThan(check.outcome.feed.version, bundleVersion)) {
    return { version: check.outcome.feed.version, url: check.downloadUrl ?? check.outcome.feed.url ?? null, whatsNew: check.outcome.feed.whatsnewHeadline ?? null, installable: check.outcome.feed.installable === true };
  }
  const last = prefs?.lastSuccessfulCheck;
  if (last?.newest && bundleVersion && last.version === bundleVersion && newerThan(last.newest, bundleVersion)) {
    return { version: last.newest, url: last.downloadUrl ?? null, whatsNew: null, installable: last.installable === true };
  }
  return null;
}

export type UpdatesFixture = { prefs: Prefs; check?: UpdateCheckView | null; checking?: boolean; bundleVersion?: string };

export function Updates({
  prefs,
  bundleVersion = null,
  onBack,
  onOpenModels,
  onChecked,
  fixture,
}: {
  prefs: Prefs | null;
  /** The live bundle version (measured by Rust) — the W2-U1 card compares against it. */
  bundleVersion?: string | null;
  onBack: () => void;
  onOpenModels: () => void;
  /** A real check finished — the shell re-reads prefs (F9 banner, Settings row). */
  onChecked?: () => void;
  fixture?: UpdatesFixture;
}) {
  const p = fixture?.prefs ?? prefs;
  const [automaticOverride, setAutomaticOverride] = useState<boolean | null>(null);
  const [savingAutomatic, setSavingAutomatic] = useState(false);
  const [automaticError, setAutomaticError] = useState(false);
  const automatic = automaticOverride ?? !p?.automaticUpdateChecksOff;
  async function changeAutomatic(value: boolean) {
    setSavingAutomatic(true);
    setAutomaticError(false);
    try {
      const saved = await api.setAutomaticUpdateChecks(value);
      setAutomaticOverride(!saved.automaticUpdateChecksOff);
      onChecked?.();
    } catch {
      setAutomaticError(true);
    } finally {
      setSavingAutomatic(false);
    }
  }
  const [checking, setChecking] = useState(fixture?.checking ?? false);
  const [check, setCheck] = useState<UpdateCheckView | null>(fixture?.check ?? null);
  const [whatsNew, setWhatsNew] = useState(false);
  const [installedVersion, setInstalledVersion] = useState<string | null>(null);
  useEffect(() => { let alive = true; api.updateInstallStatus().then(v => { if (alive) setInstalledVersion(v); }).catch(() => {}); return () => { alive = false; }; }, []);
  // The masthead banner listens, so it stops saying "You choose when to install it" (F3).
  const [justInstalled, setJustInstalled] = useState(false);
  const installed = (version: string) => { setJustInstalled(true); setInstalledVersion(version); try { window.dispatchEvent(new CustomEvent("hb:update-installed", { detail: { version } })); } catch { /* no window */ } };

  // One check at a time. A press during a check joins it instead of greying the button (F6).
  const inFlight = useRef<Promise<void> | null>(null);
  const quietRef = useRef(false);
  const [quiet, setQuiet] = useState(false);
  const runCheck = (opts?: { quiet?: boolean }) => {
    if (fixture) return Promise.resolve();
    // A press that joins a quiet recheck turns it into a normal one (progress and errors shown).
    if (inFlight.current) { if (!opts?.quiet) { quietRef.current = false; setQuiet(false); } return inFlight.current; }
    quietRef.current = !!opts?.quiet;
    setChecking(true); setQuiet(!!opts?.quiet);
    inFlight.current = (async () => {
      try {
        setCheck(await api.updateCheck(!!opts?.quiet));
      } catch {
        // A quiet recheck that fails keeps the cached card (website download) without an alarm.
        if (!quietRef.current) setCheck({ outcome: null, error: { kind: "unreachable", detail: "" }, checkedAt: null, bannerAvailable: false });
      } finally {
        inFlight.current = null;
        setChecking(false); setQuiet(false);
        onChecked?.();
      }
    })();
    return inFlight.current;
  };

  const currentVersion = fixture?.bundleVersion ?? bundleVersion;
  const available = availableUpdate(check, p, currentVersion);
  // F1: a cached newer version is not known installable until a live check says so. Ask once, quietly.
  const cachedOnly = !!available && !check && SIGNED_UPDATER && !installedVersion;
  const rechecked = useRef(false);
  useEffect(() => {
    if (!automatic || !cachedOnly || rechecked.current || fixture) return;
    rechecked.current = true;
    void runCheck({ quiet: true });
  }, [automatic, cachedOnly]); // eslint-disable-line react-hooks/exhaustive-deps
  const checkBtn = (primary: boolean) => (
    <button className={primary ? "btn" : "qbtn"} onClick={() => void runCheck()} aria-busy={checking}>
      {W5.UPD_CHECK}
    </button>
  );
  return (
    <div className="page">
      <button className="back" onClick={onBack}>
        {W5.BACK_SETTINGS}
      </button>
      <h2>{W5.UPD_TITLE}</h2>
      {currentVersion ? <p className="body update-current">This app’s version: <strong>{currentVersion.replace(/^v/, "")}</strong></p> : null}
      <p className="quiet">Updates the Hugging Bay application. Downloaded model files have their own updates.</p>
      {installedVersion ? <section className="update-new" aria-label="Installed update"><InstallUpdate version={installedVersion} installed focusRestart={justInstalled} onInstalled={installed}/></section> : available ? (
        <section className="update-new" aria-label={W5.UPD_NEW_HEAD(available.version)}>
          <p className="hero-line">{W5.UPD_NEW_HEAD(available.version)}</p>
          {SIGNED_UPDATER && available.installable ? <InstallUpdate key={available.version} version={available.version} onInstalled={installed} /> : cachedOnly && checking ? <p className="body" role="status">Checking this update can install here…</p> : <p className="body">{W5.UPD_NEW_BODY}</p>}
          <div className="actions stack">
            {available.url ? (
              <button className={SIGNED_UPDATER && available.installable ? "btn-quiet" : "btn"} onClick={() => api.openUrl(available.url!)}>
                {W5.UPD_NEW_BTN}
              </button>
            ) : null}
            {RELEASE_FEED_LIVE && available.whatsNew ? (
              <button className="btn-quiet" onClick={() => setWhatsNew((v) => !v)} aria-expanded={whatsNew}>
                {W5.UPD_WHATSNEW}
              </button>
            ) : null}
          </div>
          {RELEASE_FEED_LIVE && whatsNew && available.whatsNew ? <p className="quiet">{available.whatsNew}</p> : null}
        </section>
      ) : null}

      <p className="pref-head">{W5.UPD_WHEN}</p>
      <label>
        <input type="checkbox" checked={automatic} disabled={savingAutomatic || !!fixture || !p}
          onChange={(event) => void changeAutomatic(event.currentTarget.checked)} />
        Automatically check for updates once a day
      </label>
      {automaticError ? <p role="alert">Couldn’t save the update preference.</p> : null}

      <div className="actions">
        {/* One primary per screen: the W2-U1 download owns it when a newer version exists. */}
        {checkBtn(!available || !available.url)}
      </div>
      {checking && !quiet ? (
        <div className="check-progress" role="status" aria-live="polite">
          <p className="pref-head" style={{ margin: 0 }}>{W5.UPD_CHECKING}</p>
          <p className="quiet" style={{ marginTop: 2 }}>{W5.UPD_CHECKING_Q}</p>
        </div>
      ) : null}
      {!checking && check?.error ? (
        <div className="panel amber" role="alert">
          {check.error.kind === "offline" ? (
            <p style={{ margin: 0 }}>{W5.UPD_OFFLINE}</p>
          ) : (
            <>
              <p className="ph">Couldn’t check for an update</p>
              <p style={{ margin: 0 }}>Try again in a moment. You can keep using this version.</p>
            </>
          )}
        </div>
      ) : null}
      {!checking && check?.outcome?.kind === "upToDate" && check.checkedAt && p ? (
        <p className="confirm">{W5.UPTODATE(currentVersion ?? check.outcome.newest, relTime(check.checkedAt))}</p>
      ) : null}

      <div className="updates-foot">
        <button className="qbtn" onClick={onOpenModels}>
          {W5.MU_TITLE} ›
        </button>
      </div>
    </div>
  );
}
