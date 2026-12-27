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
  binary_present: boolean;
  core_present: boolean;
  pid: number | null;
  uptime_secs: number;
  proxy: string | null;
  warp: string | null;
  last_error: string | null;
  exit_node_active: boolean;
  paused_engine: boolean;
  socks_port: number;
  http_port: number;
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
  const { t } = useI18n();
  const w = t.warpUsque;
  const [status, setStatus] = useState<WarpStatus | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [socksPort, setSocksPort] = useState("1080");
  const [httpPort, setHttpPort] = useState("8000");
  const [portsSaved, setPortsSaved] = useState(false);
  const dirty = useRef(false);
  const mounted = useRef(true);

  const refresh = useCallback(async () => {
    try {
      const next = await invoke<WarpStatus>("warp_usque_status");
      if (!mounted.current) return;
      setStatus(next);
      if (dirty.current) return;
      setSocksPort(String(next.socks_port));
      setHttpPort(String(next.http_port));
    } catch (e) {
      if (mounted.current) setError(String(e));
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    refresh();
    const id = window.setInterval(refresh, 3000);
    return () => {
      mounted.current = false;
      window.clearInterval(id);
    };
  }, [refresh]);

  const run = useCallback(async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    setError(null);
    try {
      await fn();
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }, [refresh]);

  const running = status?.state === "running";
  const portsValid = [socksPort, httpPort].every(v => /^\d+$/.test(v) && Number(v) >= 1024 && Number(v) <= 65535);
  const startDisabled = dirty.current || !status || running || busy !== null || !status.registered || !status.binary_present ||
    (status.mode === "tun" && (!status.core_present || status.exit_node_active));

  const stateLabel = (() => {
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

  const warpLabel = !status || status.warp === null ? w.warpUnverified
    : status.warp === "on" ? w.warpOn
    : status.warp === "unverified" ? w.warpUnverified
    : w.warpOff;

  const savePorts = () => run("ports", async () => {
    await invoke("warp_usque_set_ports", {
      socksPort: Number(socksPort),
      httpPort: Number(httpPort),
    });
    dirty.current = false;
    setPortsSaved(true);
    window.setTimeout(() => setPortsSaved(false), 2000);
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
          disabled={running ? busy !== null : startDisabled}
          onClick={() => run("toggle", async () => { await invoke(running ? "warp_usque_stop" : "warp_usque_start"); if (!running) void invoke("warp_usque_refresh_trace").then(refresh).catch(() => {}); })}
        >
          {busy === "toggle" && <Loader2 size={14} className="spin" aria-hidden />}
          {running ? w.disable : w.enable}
        </button>
      </header>

      <section className="t-card warp-card">
        <div className="warp-row">
          <span className="warp-label">{stateLabel}</span>
          {running && status && (
            <span className="warp-meta">
              {status.proxy ?? "TUN"} · {fmtUptime(status.uptime_secs)} · PID {status.pid ?? "?"}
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
        {error && <div className="warp-err">{error}</div>}
      </section>

      <section className="t-card warp-card">
        <h2 className="warp-section-title">{w.modeLabel}</h2>
        <div className="warp-modes">
          {MODES.map((m) => (
            <button
              key={m.id}
              type="button"
              disabled={running || busy !== null}
              className={`warp-mode ${status?.mode === m.id ? "is-active" : ""}`}
              onClick={() => run("mode", () => invoke("warp_usque_set_mode", { mode: m.id }))}
            >
              <strong>{w[m.labelKey]}</strong>
              <span>{w[m.descKey]}</span>
            </button>
          ))}
        </div>
        {status?.mode === "tun" && <p className="warp-note">{w.tunNote}</p>}
        <div className="warp-ports">
          <label>
            {w.socksPort}
            <input
              className="t-input"
              type="number"
              min={1024}
              max={65535}
              value={socksPort}
              disabled={running || busy !== null}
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
              disabled={running || busy !== null}
              onChange={(e) => { dirty.current = true; setHttpPort(e.target.value); }}
            />
          </label>
          <button type="button" className="t-btn t-btn-ghost" disabled={!portsValid || running || busy !== null} onClick={savePorts}>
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
            disabled={busy !== null || running || !!status?.registered}
            onClick={() => { if (window.confirm(w.registerHint)) void run("register", () => invoke("warp_usque_register")); }}
          >
            {busy === "register" ? w.starting : w.register}
          </button>
          <button
            type="button"
            className="t-btn t-btn-ghost"
            disabled={busy !== null || running || !status?.registered}
            onClick={() => run("enroll", () => invoke("warp_usque_enroll"))}
          >
            {busy === "enroll" ? w.starting : w.enroll}
          </button>
          <button
            type="button"
            className="t-btn t-btn-ghost"
            disabled={busy !== null}
            onClick={() => run("trace", () => invoke("warp_usque_refresh_trace"))}
          >
            <RefreshCw size={14} aria-hidden /> {w.check}
          </button>
        </div>
        <p className="warp-note">{w.registerHint}</p>
        <p className="warp-note">{status?.registered ? w.registered : w.notRegistered}</p>
        <p className="warp-note">{w.isolationNote}</p>
      </section>
    </div>
  );
};
