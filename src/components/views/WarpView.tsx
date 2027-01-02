import React, { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertTriangle, Cloud, Loader2, RefreshCw } from "lucide-react";
import { useI18n } from "../../i18n";
import "./warp.css";

type WarpMode = "socks5" | "tun" | "http";

interface WarpStatus {
  state: string;
  mode: WarpMode;
  registered: boolean;
  team: string | null;
  personal_registered: boolean;
  binary_present: boolean;
  core_present: boolean;
  pid: number | null;
  uptime_secs: number;
  proxy: string | null;
  warp: string | null;
  transport?: string | null;
  last_error: string | null;
  exit_node_active: boolean;
  paused_engine: boolean;
  coexist_zapret?: boolean;
  socks_port: number;
  http_port: number;
}

export function validWarpPorts(socks: string, http: string): boolean {
  return [socks, http].every(v => /^\d+$/.test(v) && Number(v) >= 1024 && Number(v) <= 65535);
}

const MODES: { id: WarpMode; labelKey: "modeSocks5" | "modeTun" | "modeHttp"; descKey: "modeSocks5Desc" | "modeTunDesc" | "modeHttpDesc" }[] = [
  { id: "socks5", labelKey: "modeSocks5", descKey: "modeSocks5Desc" },
  { id: "tun", labelKey: "modeTun", descKey: "modeTunDesc" },
  { id: "http", labelKey: "modeHttp", descKey: "modeHttpDesc" },
];

function fmtUptime(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  return `${h ? `${h}ч ` : ""}${h || m ? `${m}м ` : ""}${s}с`;
}

export const WarpView: React.FC = () => {
  const { t, language } = useI18n();
  const w = t.warpUsque;
  const [status, setStatus] = useState<WarpStatus | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const [coexistZapret, setCoexistZapret] = useState(false);
  const [socksPort, setSocksPort] = useState("1080");
  const [httpPort, setHttpPort] = useState("8000");
  const [teamDraft, setTeamDraft] = useState("");
  const tokenInput = useRef<HTMLInputElement>(null);
  const consentedTeam = useRef<string | null>(null);
  const [portsSaved, setPortsSaved] = useState(false);
  const dirty = useRef(false);
  const mounted = useRef(true);
  const revision = useRef(0);
  const querying = useRef<number | null>(null);
  const busyRef = useRef<string | null>(null);
  const statusRef = useRef<WarpStatus | null>(null);
  const traceTime = useRef(0);
  const startRequest = useRef<string | null>(null);
  const cancelInFlight = useRef(false);
  const savedTimer = useRef<number | null>(null);

  const refresh = useCallback(async (checkTrace = false) => {
    const expected = ++revision.current;
    querying.current = expected;
    if (checkTrace) traceTime.current = Date.now();
    try {
      const next = await invoke<WarpStatus>(checkTrace ? "warp_usque_refresh_trace" : "warp_usque_status");
      if (!mounted.current || expected !== revision.current) return;
      statusRef.current = next;
      setStatus(next);
      setStatusError(null);
      if (dirty.current) return;
      setSocksPort(String(next.socks_port));
      setHttpPort(String(next.http_port));
    } catch (e) {
      if (mounted.current && expected === revision.current) setStatusError(String(e));
    } finally {
      if (querying.current === expected) querying.current = null;
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    void refresh();
    const poll = () => {
      if (document.hidden || busyRef.current || querying.current !== null) return;
      const checkTrace = statusRef.current?.state === "running" && Date.now() - traceTime.current >= 20_000;
      void refresh(checkTrace);
    };
    const id = window.setInterval(poll, 3000);
    document.addEventListener("visibilitychange", poll);
    return () => {
      mounted.current = false;
      revision.current++;
      window.clearInterval(id);
      if (savedTimer.current !== null) window.clearTimeout(savedTimer.current);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [refresh]);

  const run = useCallback(async (key: string, fn: () => Promise<unknown>) => {
    if (busyRef.current) return;
    busyRef.current = key;
    revision.current++; // A late pre-action poll must never replace new state.
    setBusy(key);
    setError(null);
    try {
      await fn();
    } catch (e) {
      if (mounted.current) setError(String(e));
    } finally {
      if (mounted.current) await refresh(); // also show rollback or failed-start state
      busyRef.current = null;
      if (mounted.current) setBusy(null);
    }
  }, [refresh]);

  const cancelStart = async () => {
    const requestId = startRequest.current;
    if (!requestId || cancelInFlight.current) return;
    cancelInFlight.current = true;
    setCancelling(true);
    try { await invoke("warp_usque_stop", { requestId }); }
    catch (e) { if (mounted.current) setError(String(e)); }
    finally {
      cancelInFlight.current = false;
      if (mounted.current) { setCancelling(false); if (!busyRef.current) void refresh(); }
    }
  };
  const toggle = () => {
    if (busyRef.current === "start") { void cancelStart(); return; }
    if (busyRef.current) return;
    if (statusRef.current?.state === "running") {
      void run("stop", () => invoke("warp_usque_stop", { requestId: null }));
      return;
    }
    const requestId = Date.now().toString(36) + "-" + Math.random().toString(36).slice(2);
    startRequest.current = requestId;
    void run("start", async () => {
      try { await invoke("warp_usque_start", { requestId, coexistZapret: statusRef.current?.mode === "tun" && coexistZapret }); }
      finally { if (startRequest.current === requestId) startRequest.current = null; traceTime.current = Date.now(); }
    });
  };

  const running = status?.state === "running";
  const teamName = teamDraft.trim().toLowerCase();
  const teamValid = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(teamName);
  const accountDisabled = !status || running || busy !== null;
  const selectTeam = () => void run("account", async () => {
    if (!teamValid) return;
    await invoke("warp_usque_select_account", { team: teamName });
    consentedTeam.current = null;
    if (tokenInput.current) tokenInput.current.value = "";
  });
  const confirmTeam = () => {
    if (!status?.team) return false;
    if (consentedTeam.current === status.team) return true;
    if (!window.confirm(w.teamConsent)) return false;
    consentedTeam.current = status.team;
    return true;
  };
  const signIn = () => {
    if (!status?.team || accountDisabled || !confirmTeam()) return;
    void run("login", () => invoke("warp_usque_team_login", { team: status.team }));
  };
  const registerTeam = () => {
    const field = tokenInput.current;
    const jwt = field?.value.trim();
    if (!field || !jwt || !status?.team || accountDisabled || !confirmTeam()) return;
    field.value = "";
    consentedTeam.current = null; // Consent applies to this registration attempt only.
    void run("team-register", async () => {
      try { await invoke("warp_usque_team_register", { team: status.team, jwt }); }
      catch (error) {
        // Only map exact, non-secret codes. Never render raw IPC errors or tokens.
        const code = typeof error === 'string' ? error : '';
        throw new Error(code === 'WARP_TOKEN_EXPIRED' ? w.teamExpired : code === 'WARP_TOKEN_WRONG_ORG' ? w.teamWrongOrg : code === 'WARP_TOKEN_INVALID' ? w.teamInvalid : w.teamFailed);
      }
    });
  };
  const portsValid = validWarpPorts(socksPort, httpPort);
  const startDisabled = dirty.current || !status || running || busy !== null || !status.registered || !status.binary_present ||
    (status.mode === "tun" && (!status.core_present || status.exit_node_active));

  const stateLabel = (() => {
    if (busy === "start") return cancelling ? w.stopping : w.starting;
    if (busy === "stop") return w.stopping;
    if (!status) return w.starting;
    switch (status.state) {
      case "running": return w.running;
      case "missing_binary": return w.missingBinary;
      case "missing_core": return w.missingWintun;
      case "not_registered": return w.notRegistered;
      case "error": return w.error;
      default: return w.stopped;
    }
  })();

  const warpLabel = status?.warp === "on" ? w.warpOn
    : status?.warp === "off" ? w.warpOff
    : w.warpUnverified;

  const savePorts = () => run("ports", async () => {
    await invoke("warp_usque_set_ports", {
      socksPort: Number(socksPort),
      httpPort: Number(httpPort),
    });
    dirty.current = false;
    if (mounted.current) {
      setPortsSaved(true);
      if (savedTimer.current !== null) window.clearTimeout(savedTimer.current);
      savedTimer.current = window.setTimeout(() => setPortsSaved(false), 2000);
    }
  });

  return (
    <div className="warp-view">
      <header className="warp-head">
        <div className="warp-head-title">
          <Cloud size={20} aria-hidden />
          <div>
            <h1>{w.title}</h1>
            <p>{w.subtitle}</p>
          </div>
        </div>
        <button
          type="button"
          className={`warp-toggle ${running ? "is-on" : ""}`}
          disabled={busy === "start" ? cancelling : running ? busy !== null : startDisabled}
          onClick={toggle}
        >
          {(busy === "start" || busy === "stop") && <Loader2 size={14} className="spin" aria-hidden />}
          {busy === "start" ? (cancelling ? w.stopping : w.disable) : running ? w.disable : w.enable}
        </button>
      </header>

      <section className="t-card warp-card">
        <div className="warp-row">
          <span className="warp-label">{stateLabel}</span>
          {running && status && (
            <span className="warp-meta">
              {status.proxy ?? "TUN"} · {status.transport ?? w.warpUnverified} · {fmtUptime(status.uptime_secs)} · PID {status.pid ?? "?"}
            </span>
          )}
        </div>
        {status?.exit_node_active && (
          <div className="warp-warn"><AlertTriangle size={14} aria-hidden /> {w.exitNodeBlocked}</div>
        )}
        {status?.paused_engine && (
          <div className="warp-note">{w.pausedEngine}</div>
        )}
        {status?.last_error && (
          <div className="warp-err">{w.lastError}: {status.last_error}</div>
        )}
        {(error || statusError) && (error || statusError) !== status?.last_error && <div className="warp-err">{error || statusError}</div>}
      </section>

      <section className="t-card warp-card">
        <h2 className="warp-section-title">{w.accountLabel}</h2>
        <div className="warp-row">
          <span className="warp-label">{status?.team ? `Zero Trust · ${status.team}` : w.personalAccount}</span>
          <span className="warp-meta">{status?.registered ? w.registered : w.notRegistered}</span>
        </div>
        <div className="warp-actions">
          <button type="button" className="t-btn t-btn-ghost" disabled={accountDisabled || !status?.team}
            onClick={() => { consentedTeam.current = null; void run("account", () => invoke("warp_usque_select_account", { team: null })); }}>
            {w.personalAccount}{status?.personal_registered ? " ✓" : ""}
          </button>
          <label className="warp-account-field">
            {w.teamLabel}
            <input className="t-input" type="text" maxLength={63} autoComplete="off" spellCheck={false}
              placeholder="my-team" value={teamDraft} disabled={accountDisabled}
              onChange={e => setTeamDraft(e.target.value)} />
          </label>
          <button type="button" className="t-btn t-btn-primary" disabled={accountDisabled || !teamValid || teamName === status?.team}
            onClick={selectTeam}>{w.selectTeam}</button>
        </div>
        {status?.team && !status.registered && (
          <>
            <p className="warp-note">{w.teamLoginHint}</p>
            <button type="button" className="t-btn t-btn-primary" disabled={accountDisabled || !status.binary_present}
              onClick={signIn}>{w.teamLogin}</button>
            <label className="warp-account-field">
              {w.teamLoginUrl}
              <input className="t-input" type="text" readOnly spellCheck={false}
                value={`https://${status.team}.cloudflareaccess.com/warp`} onFocus={e => e.currentTarget.select()} />
            </label>
            <label className="warp-account-field">
              {w.teamToken}
              <input ref={tokenInput} className="t-input" type="password" autoComplete="off" spellCheck={false}
                maxLength={16384} disabled={accountDisabled} />
            </label>
            <button type="button" className="t-btn t-btn-primary" disabled={accountDisabled || !status.binary_present}
              onClick={registerTeam}>{busy === "team-register" ? w.starting : w.teamRegister}</button>
          </>
        )}
        {status?.team && <button type="button" className="t-btn t-btn-ghost" disabled={accountDisabled}
          onClick={() => { if (window.confirm(w.forgetTeamConfirm)) void run("reset-account", () => invoke("warp_usque_reset_account", { team: status.team })); }}>
          {w.forgetTeam}
        </button>}
        <p className="warp-note">{w.teamPrivacy}</p>
      </section>

      <section className="t-card warp-card">
        <h2 className="warp-section-title">{w.modeLabel}</h2>
        <div className="warp-modes">
          {MODES.map((m) => (
            <button
              key={m.id}
              type="button"
              disabled={!status || running || busy !== null}
              className={`warp-mode ${status?.mode === m.id ? "is-active" : ""}`}
              onClick={() => run("mode", () => invoke("warp_usque_set_mode", { mode: m.id }))}
            >
              <strong>{w[m.labelKey]}</strong>
              <span>{w[m.descKey]}</span>
            </button>
          ))}
        </div>
        {status?.mode === "tun" && <><p className="warp-note">{w.tunNote}</p>
          <label className="warp-note"><input type="checkbox" disabled={running || busy!==null}
            checked={running ? !!status.coexist_zapret : coexistZapret} onChange={e=>setCoexistZapret(e.target.checked)}/>
            {{ru:" TUN + zapret2 (экспериментально)",uk:" TUN + zapret2 (експериментально)",en:" TUN + zapret2 (experimental)"}[language]}</label>
          <p className="warp-note">{{ru:"Один TUN. Внешнее соединение WARP и виртуальный адаптер исключены из захвата zapret.",
              uk:"Один TUN. Зовнішнє з’єднання WARP та віртуальний адаптер виключено із захоплення zapret.",
              en:"One TUN. The WARP transport and virtual adapter are excluded from zapret capture."}[language]}</p></>}
        <div className="warp-ports">
          <label>
            {w.socksPort}
            <input
              className="t-input"
              type="number"
              min={1024}
              max={65535}
              value={socksPort}
              disabled={!status || running || busy !== null}
              onChange={(e) => { dirty.current = true; setSocksPort(e.target.value); }}
            />
          </label>
          <label>
            {w.httpPort}
            <input
              className="t-input"
              type="number"
              min={1024}
              max={65535}
              value={httpPort}
              disabled={!status || running || busy !== null}
              onChange={(e) => { dirty.current = true; setHttpPort(e.target.value); }}
            />
          </label>
          <button type="button" className="t-btn t-btn-ghost" disabled={!status || !dirty.current || !portsValid || running || busy !== null} onClick={savePorts}>
            {portsSaved ? w.saved : w.savePorts}
          </button>
        </div>
        {!portsValid && <p className="warp-err" role="alert">TCP · 1024–65535</p>}
      </section>

      <section className="t-card warp-card">
        <h2 className="warp-section-title">{w.statusWarp}: {warpLabel}</h2>
        <div className="warp-actions">
          <button
            type="button"
            className="t-btn t-btn-primary"
            disabled={!status?.binary_present || busy !== null || running || !!status?.registered || !!status?.team}
            onClick={() => { if (window.confirm(w.registerHint)) void run("register", () => invoke("warp_usque_register")); }}
          >
            {busy === "register" ? w.starting : w.register}
          </button>
          <button
            type="button"
            className="t-btn t-btn-ghost"
            disabled={!status?.binary_present || busy !== null || running || !status?.registered}
            onClick={() => run("enroll", () => invoke("warp_usque_enroll"))}
          >
            {busy === "enroll" ? w.starting : w.enroll}
          </button>
          <button
            type="button"
            className="t-btn t-btn-ghost"
            disabled={!running || busy !== null}
            onClick={() => run("trace", async () => { traceTime.current = Date.now(); await invoke("warp_usque_refresh_trace"); })}
          >
            <RefreshCw size={14} aria-hidden /> {w.check}
          </button>
        </div>
        {!status?.team && <p className="warp-note">{w.registerHint}</p>}
        <p className="warp-note">{status?.registered ? w.registered : w.notRegistered}</p>
        <p className="warp-note">{w.isolationNote}</p>
      </section>
    </div>
  );
};
