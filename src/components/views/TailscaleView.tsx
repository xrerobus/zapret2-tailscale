import React, { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  AlertTriangle,
  ArrowRightLeft,
  Check,
  ExternalLink,
  Globe2,
  KeyRound,
  Loader2,
  LogOut,
  Power,
  PowerOff,
  RefreshCw,
  Save,
  ShieldCheck,
  Terminal,
  Waypoints,
} from "lucide-react";
import { useI18n } from "../../i18n";
import { notifyUser } from "../../utils/notify";
import type { ExitGuardView } from "../../types";

export interface TailscalePeer {
  id: string;
  hostname: string;
  dns_name: string;
  os: string;
  ips: string[];
  online: boolean;
  exit_node_option: boolean;
  is_exit_node: boolean;
}

export interface TailscaleExitNode {
  id: string;
  name: string;
  online: boolean;
  ips: string[];
}

export type TailscaleGuard = ExitGuardView;

export interface TailscalePrefs {
  accept_routes: boolean;
  exit_node_allow_lan_access: boolean;
  accept_dns: boolean;
  ssh: boolean;
  shields_up: boolean;
  unattended: boolean;
  advertise_exit_node: boolean;
  advertise_routes: string[];
  auto_update?: boolean | null;
  update_check?: boolean | null;
}

export interface TailscaleStatus {
  installed: boolean;
  cli_version: string | null;
  backend_state: string;
  auth_url: string | null;
  hostname: string;
  dns_name: string | null;
  ips: string[];
  tailnet: string | null;
  magic_dns_suffix: string | null;
  health: string[];
  exit_node: TailscaleExitNode | null;
  peers: TailscalePeer[];
  guard: TailscaleGuard;
  prefs: TailscalePrefs | null;
  error: string | null;
}

interface TailscaleUpdateStatus {
  installed_version: string | null;
  latest_version: string | null;
  update_available: boolean;
  auto_update: boolean;
  last_check: number | null;
  last_error: string | null;
  busy: boolean;
}

interface PrefsDraft {
  allowLan: boolean;
  advertiseExitNode: boolean;
  advertiseRoutes: string;
  acceptRoutes: boolean;
  acceptDns: boolean;
  ssh: boolean;
  shieldsUp: boolean;
  unattended: boolean;
}

function draftFromPrefs(p: TailscalePrefs): PrefsDraft {
  return {
    allowLan: p.exit_node_allow_lan_access,
    advertiseExitNode: p.advertise_exit_node,
    advertiseRoutes: (p.advertise_routes || []).join(", "),
    acceptRoutes: p.accept_routes,
    acceptDns: p.accept_dns,
    ssh: p.ssh,
    shieldsUp: p.shields_up,
    unattended: p.unattended,
  };
}

function formatEpoch(epoch: number | null): string {
  if (!epoch) return "";
  try {
    return new Date(epoch * 1000).toLocaleString();
  } catch {
    return String(epoch);
  }
}

const Section: React.FC<{
  icon: React.ReactNode;
  title: string;
  children: React.ReactNode;
}> = ({ icon, title, children }) => (
  <section className="rounded-card border border-line bg-surface p-4 space-y-3">
    <h2 className="flex items-center gap-2 text-sm font-semibold text-ink">
      {icon}
      {title}
    </h2>
    {children}
  </section>
);

const Row: React.FC<{
  label: string;
  value?: React.ReactNode;
  mono?: boolean;
}> = ({ label, value, mono }) => (
  <div className="flex items-start justify-between gap-4 text-xs">
    <span className="text-ink4 shrink-0">{label}</span>
    <span className={`text-ink2 text-right break-all ${mono ? "font-mono" : ""}`}>{value ?? "—"}</span>
  </div>
);

const Toggle: React.FC<{
  label: string;
  desc?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (v: boolean) => void;
}> = ({ label, desc, checked, disabled, onChange }) => (
  <label className={`flex items-start gap-3 rounded-panel border border-line bg-app p-3 ${disabled ? "opacity-60" : "cursor-pointer"}`}>
    <input
      type="checkbox"
      className="mt-0.5 h-4 w-4 accent-current"
      checked={checked}
      disabled={disabled}
      onChange={(e) => onChange(e.target.checked)}
    />
    <span className="space-y-0.5">
      <span className="block text-xs font-medium text-ink">{label}</span>
      {desc && <span className="block text-[11px] leading-relaxed text-ink4">{desc}</span>}
    </span>
  </label>
);

export const TailscaleView: React.FC = () => {
  const { t } = useI18n();
  const ts = t.tailscale;

  const [status, setStatus] = useState<TailscaleStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState<PrefsDraft | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [update, setUpdate] = useState<TailscaleUpdateStatus | null>(null);
  const [updateBusy, setUpdateBusy] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [authKey, setAuthKey] = useState("");

  const edited=useRef(new Set<keyof PrefsDraft>());
  const mounted = useRef(true);
  const busyRef = useRef(false);
  busyRef.current = busy !== null || updateBusy;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const refresh = useCallback(async () => {
    try {
      const next = await invoke<TailscaleStatus>("get_tailscale_status");
      if (!mounted.current) return;
      setStatus(next);
      setError(null);
      // Do not overwrite the user's unsaved edits on background polls.
      setDraft(prev=>{if(!next.prefs)return prev;const fresh=draftFromPrefs(next.prefs);if(prev)for(const key of edited.current)Object.assign(fresh,{[key]:prev[key]});return fresh;});
      setLoading(false);
    } catch (e) {
      if (!mounted.current) return;
      setError(String(e));
      setLoading(false);
    }
  }, []);

  const refreshUpdate = useCallback(async () => {
    try {
      const next = await invoke<TailscaleUpdateStatus>("get_tailscale_update_status");
      if (mounted.current) setUpdate(next);
    } catch {
      /* update status is optional */
    }
  }, []);

  useEffect(() => {
    void refresh();
    void refreshUpdate();
    const timer = window.setInterval(() => {
      if (!document.hidden && !busyRef.current) void refresh();
    }, 4000);
    return () => window.clearInterval(timer);
  }, [refresh, refreshUpdate]);

  const fail = useCallback((e: unknown) => {
    setError(String(e));
  }, []);

  const runAction = useCallback(
    async (kind: string, fn: () => Promise<void>, doneMsg?: string, doneTitle?: string) => {
      if (busyRef.current) return;
      setBusy(kind);
      setError(null);
      setNote(null);
      try {
        await fn();
        await refresh();
        if (doneMsg) {
          setNote(doneMsg);
          if (doneTitle) void notifyUser(doneTitle, doneMsg);
        }
      } catch (e) {
        fail(e);
      } finally {
        if (mounted.current) setBusy(null);
      }
    },
    [refresh, fail]
  );

  // ---- Tailscale update actions ----

  const checkUpdate = useCallback(async () => {
    if (updateBusy) return;
    setUpdateBusy(true);
    setUpdateError(null);
    try {
      const next = await invoke<TailscaleUpdateStatus>("check_tailscale_update");
      if (mounted.current) setUpdate(next);
      if (next.last_error) setUpdateError(next.last_error);
    } catch (e) {
      if (mounted.current) setUpdateError(String(e));
    } finally {
      if (mounted.current) setUpdateBusy(false);
    }
  }, [updateBusy]);

  const installUpdate = useCallback(async () => {
    if (updateBusy) return;
    setUpdateBusy(true);
    setUpdateError(null);
    try {
      const next = await invoke<TailscaleUpdateStatus>("install_tailscale_update");
      if (mounted.current) {
        setUpdate(next);
        if (!next.update_available && !next.last_error) setNote(ts.updateDone);
      }
      await refresh();
    } catch (e) {
      if (mounted.current) setUpdateError(String(e));
    } finally {
      if (mounted.current) setUpdateBusy(false);
    }
  }, [updateBusy, refresh, ts.updateDone]);

  const toggleAutoUpdate = useCallback(
    async (enabled: boolean) => {
      if (updateBusy) return;
      setUpdateBusy(true);
      setUpdateError(null);
      try {
        await invoke<boolean>("set_tailscale_auto_update", { enabled });
        const next = await invoke<TailscaleUpdateStatus>("get_tailscale_update_status");
        if (mounted.current) setUpdate(next);
      } catch (e) {
        if (mounted.current) setUpdateError(String(e));
      } finally {
        if (mounted.current) setUpdateBusy(false);
      }
    },
    [updateBusy]
  );

  // ---- Status actions ----

  const handleConnect = useCallback(() => {
    void runAction("connect", async () => {
      const res = await invoke<{ auth_url: string | null }>("tailscale_up");
      if (res.auth_url) {
        await invoke("open_external_url", { url: res.auth_url });
        if (mounted.current) {
          setNote(ts.loginOpened);
          void notifyUser(ts.title, ts.loginOpened);
        }
      } else if (mounted.current) {
        setNote(ts.connected);
        void notifyUser(ts.title, ts.connected);
      }
    });
  }, [runAction, ts.loginOpened, ts.connected, ts.title]);

  const handleLoginWithKey = useCallback(() => {
    const key = authKey.trim();
    if (!key) {
      fail(ts.authKeyRequired);
      return;
    }
    void runAction(
      "login-key",
      async () => {
        await invoke("tailscale_login_with_key", { key });
        if (mounted.current) setAuthKey("");
      },
      ts.connected,
      ts.actionDoneTitle
    );
  }, [authKey, fail, runAction, ts.actionDoneTitle, ts.authKeyRequired, ts.connected]);

  const handleDisconnect = useCallback(() => {
    void runAction("disconnect", async () => {
      await invoke("tailscale_down");
    }, ts.disconnected);
  }, [runAction, ts.disconnected]);

  const handleLogout = useCallback(() => {
    if (!window.confirm(ts.logoutConfirm)) return;
    void runAction("logout", async () => {
      await invoke("tailscale_logout");
    }, ts.loggedOut);
  }, [runAction, ts.logoutConfirm, ts.loggedOut]);

  const handleExitNode = useCallback(
    (target: string | null) => {
      void runAction(
        "exit-node",
        async () => {
          await invoke("tailscale_set_exit_node", { target });
        },
        ts.exitNodeSelected
      );
    },
    [runAction, ts.exitNodeSelected]
  );

  const handleOpenAuthUrl = useCallback(async () => {
    const url = status?.auth_url;
    if (!url) return;
    try {
      await invoke("open_external_url", { url });
    } catch (e) {
      fail(e);
    }
  }, [status?.auth_url, fail]);

  const handleOpenClient = useCallback(async () => {
    try {
      await invoke("open_tailscale_client");
    } catch (e) {
      fail(e);
    }
  }, [fail]);

  const handleOpenAdmin = useCallback(async () => {
    try {
      await invoke("open_external_url", {
        url: "https://login.tailscale.com/admin/machines",
      });
    } catch (e) {
      fail(e);
    }
  }, [fail]);

  const savePrefs = useCallback(async () => {
    if (!draft || !status?.prefs) return;
    const orig = status.prefs;
    const routes = draft.advertiseRoutes
      .split(/[\s,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    const badRoutes =
      draft.advertiseRoutes.trim().length > 0 &&
      routes.length === 0;
    if (badRoutes) {
      setError(ts.badRoutes);
      return;
    }
    const patch: Record<string, unknown> = {};
    if (draft.allowLan !== orig.exit_node_allow_lan_access)
      patch.exitNodeAllowLanAccess = draft.allowLan;
    if (draft.advertiseExitNode !== orig.advertise_exit_node)
      patch.advertiseExitNode = draft.advertiseExitNode;
    if (cleanRoutes(draft.advertiseRoutes) !== cleanRoutes((orig.advertise_routes || []).join(",")))
      patch.advertiseRoutes = cleanRoutes(draft.advertiseRoutes);
    if (draft.acceptRoutes !== orig.accept_routes) patch.acceptRoutes = draft.acceptRoutes;
    if (draft.acceptDns !== orig.accept_dns) patch.acceptDns = draft.acceptDns;
    if (draft.ssh !== orig.ssh) patch.ssh = draft.ssh;
    if (draft.shieldsUp !== orig.shields_up) patch.shieldsUp = draft.shieldsUp;
    if (draft.unattended !== orig.unattended) patch.unattended = draft.unattended;
    if (Object.keys(patch).length === 0) {
      setNote(ts.noChanges);
      return;
    }
    setBusy("save");
    setError(null);
    setNote(null);
    try {
      await invoke("tailscale_apply_prefs", { patch });
      const next = await invoke<TailscaleStatus>("get_tailscale_status");
      if (!mounted.current) return;
      setStatus(next);
      edited.current.clear();
      setDraft(next.prefs ? draftFromPrefs(next.prefs) : null);
      setNote(ts.prefsSaved);
      void notifyUser(ts.title, ts.prefsSaved);
    } catch (e) {
      fail(e);
    } finally {
      if (mounted.current) setBusy(null);
    }
  }, [draft, status?.prefs, ts, fail]);

  const [health,setHealth] = useState<boolean[] | null>(null);
  const exitId = status?.exit_node?.id;
  const online = status?.exit_node?.online;
  useEffect(() => {
    setHealth(null);
    if (!exitId || !online) return;
    let cancelled = false;
    const check = () => {
      void invoke<boolean[]>("exit_diagnostics").then(v => {
        if (!cancelled) setHealth(v);
      }).catch(() => { if (!cancelled) setHealth(null); });
    };
    const first = window.setTimeout(check, 2500);
    const timer = window.setInterval(check, 60000);
    return () => { cancelled = true; window.clearTimeout(first); window.clearInterval(timer); };
  },[exitId,online]);
  const guard = status?.guard;
  const guardActive = !!guard && (guard.exit_node_active || guard.paused);
  const prefs = status?.prefs ?? null;
  const draftDirty =
    !!draft &&
    !!prefs &&
    (draft.allowLan !== prefs.exit_node_allow_lan_access ||
      draft.advertiseExitNode !== prefs.advertise_exit_node ||
      cleanRoutes(draft.advertiseRoutes) !== cleanRoutes(prefs.advertise_routes.join(",")) ||
      draft.acceptRoutes !== prefs.accept_routes ||
      draft.acceptDns !== prefs.accept_dns ||
      draft.ssh !== prefs.ssh ||
      draft.shieldsUp !== prefs.shields_up ||
      draft.unattended !== prefs.unattended);

  const setDraftField = <K extends keyof PrefsDraft>(key: K, value: PrefsDraft[K]) => {
    edited.current.add(key);
    setDraft((prev) => (prev ? { ...prev, [key]: value } : prev));
  };

  const exitPeers = (status?.peers || []).filter((p) => p.exit_node_option);
  const running = status?.backend_state === "Running";
  const needsLogin = status?.backend_state === "NeedsLogin" || status?.backend_state === "Stopped";

  return (
    <div className="space-y-4 overflow-y-auto pr-1">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-base font-semibold text-ink">{ts.title}</h1>
          <p className="text-xs text-ink4">{ts.subtitle}</p>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            className="t-btn t-btn-ghost"
            disabled={loading || busy !== null}
            onClick={() => void refresh()}
          >
            <RefreshCw className={`h-4 w-4 ${loading ? "animate-spin" : ""}`} />
            {ts.refresh}
          </button>
        </div>
      </div>

      {error && (
        <div className="flex items-start gap-3 rounded-card border border-danger-line bg-danger-wash p-3 text-xs text-ink2">
          <AlertTriangle className="h-4 w-4 shrink-0 text-danger" />
          <span className="flex-1 break-words">{error}</span>
        </div>
      )}

      {note && (
        <div className="flex items-start gap-3 rounded-card border border-line bg-app p-3 text-xs text-ink2">
          <Check className="h-4 w-4 shrink-0 text-success" />
          <span className="flex-1 break-words">{note}</span>
        </div>
      )}

      {exitId && <div className="rounded-card border p-3 text-xs" role="status">
        <strong>Exit Node · {status?.exit_node?.name} · {online ? ts.online : ts.offline}</strong>
        <div className="flex gap-4 mt-2">{["IPv4","IPv6","DNS"].map((item,i) =>
          <span key={item} className={!health ? "text-ink4" : health[i] ? "text-success" : "text-warn"}>
            {item} {health ? (health[i] ? "✓" : "×") : "—"}
          </span>)}</div>
        <div className="text-ink4 mt-1">Cloudflare HTTPS · DNS example.com</div>
      </div>}
      {guardActive && (
        <div className="flex items-start gap-3 rounded-card border border-warnline bg-warnwash p-4 text-xs text-ink2 leading-relaxed">
          <ShieldCheck className="h-4 w-4 shrink-0 mt-0.5 text-warn" />
          <div className="space-y-1 flex-1 min-w-0">
            <div className="font-semibold text-ink">{ts.guardTitle}</div>
            <div>
              {guard?.paused
                ? guard.resume_pending
                  ? ts.guardResumePending
                  : ts.guardPaused
                : ts.guardActive}
            </div>
            {guard?.last_error && (
              <div className="text-danger">
                {ts.guardError}: {guard.last_error}
              </div>
            )}
            <div className="text-ink4">{ts.guardAutoNote}</div>
          </div>
        </div>
      )}

      {status && !status.installed && (
        <div className="flex items-start gap-3 rounded-card border border-warnline bg-warnwash p-4 text-xs text-ink2 leading-relaxed">
          <AlertTriangle className="h-4 w-4 shrink-0 mt-0.5 text-warn" />
          <div className="space-y-1">
            <div className="font-semibold text-ink">{ts.notInstalledTitle}</div>
            <div>{ts.notInstalledBody}</div>
            {status.error && <div className="text-ink4 break-words">{status.error}</div>}
          </div>
        </div>
      )}

      <Section icon={<Waypoints className="h-4 w-4 text-accent" />} title={ts.statusTitle}>
        {loading && !status ? (
          <div className="flex items-center gap-2 text-xs text-ink4">
            <Loader2 className="h-4 w-4 animate-spin" />
            {ts.loading}
          </div>
        ) : !status ? (
          <div className="text-xs text-ink4">{ts.unavailable}</div>
        ) : (
          <>
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              <Row
                label={ts.backendState}
                value={
                  <span className="inline-flex items-center gap-1.5">
                    <span
                      className={`h-2 w-2 rounded-full ${
                        running ? "bg-success" : needsLogin ? "bg-warn" : "bg-ink5"
                      }`}
                    />
                    {status.backend_state || "—"}
                  </span>
                }
              />
              <Row label={ts.version} value={status.cli_version ?? "—"} mono />
              <Row label={ts.hostname} value={status.hostname || "—"} mono />
              <Row label={ts.dnsName} value={status.dns_name ?? "—"} mono />
              <Row label={ts.ips} value={status.ips.length ? status.ips.join(", ") : "—"} mono />
              <Row label={ts.tailnet} value={status.tailnet ?? "—"} />
              <Row label={ts.magicDns} value={status.magic_dns_suffix ?? "—"} mono />
            </div>

            {status.auth_url && (
              <div className="rounded-panel border border-line bg-app p-3 space-y-2 text-xs">
                <div className="text-ink2">{ts.authUrlHint}</div>
                <div className="flex flex-wrap items-center gap-2">
                  <button type="button" className="t-btn t-btn-primary" onClick={() => void handleOpenAuthUrl()}>
                    <ExternalLink className="h-4 w-4" />
                    {ts.openAuthUrl}
                  </button>
                  <span className="font-mono text-[11px] text-ink4 break-all">{status.auth_url}</span>
                </div>
              </div>
            )}

            {status.health.length > 0 && (
              <div className="rounded-panel border border-warnline bg-warnwash p-3 space-y-1 text-xs">
                <div className="font-medium text-ink">{ts.healthTitle}</div>
                {status.health.map((h, i) => (
                  <div key={i} className="text-ink2 break-words">
                    {h}
                  </div>
                ))}
              </div>
            )}

            <div className="flex flex-wrap items-center gap-2">
              {running ? (
                <button
                  type="button"
                  className="t-btn t-btn-ghost"
                  disabled={busy !== null}
                  onClick={handleDisconnect}
                >
                  {busy === "disconnect" ? <Loader2 className="h-4 w-4 animate-spin" /> : <PowerOff className="h-4 w-4" />}
                  {ts.disconnect}
                </button>
              ) : (
                <button
                  type="button"
                  className="t-btn t-btn-primary"
                  disabled={busy !== null || !status.installed}
                  onClick={handleConnect}
                >
                  {busy === "connect" ? <Loader2 className="h-4 w-4 animate-spin" /> : <Power className="h-4 w-4" />}
                  {ts.connect}
                </button>
              )}
              <button
                type="button"
                className="t-btn t-btn-ghost"
                disabled={busy !== null || !status.installed}
                onClick={handleLogout}
              >
                {busy === "logout" ? <Loader2 className="h-4 w-4 animate-spin" /> : <LogOut className="h-4 w-4" />}
                {ts.logout}
              </button>
              {busy && <span className="text-xs text-ink4">{ts.working}</span>}
            </div>

            {!running && status.installed && (
              <div className="rounded-panel border border-line bg-app p-3 space-y-2">
                <div className="flex items-center gap-2 text-xs font-medium text-ink">
                  <KeyRound className="h-4 w-4 text-accent" />
                  {ts.authKeyTitle}
                </div>
                <p className="text-[11px] leading-relaxed text-ink4">{ts.authKeyHint}</p>
                <div className="flex flex-wrap items-center gap-2">
                  <input
                    type="password"
                    className="min-w-0 flex-1 rounded-panel border border-line bg-surface px-3 py-1.5 font-mono text-xs text-ink outline-none focus:border-accent"
                    placeholder={ts.authKeyPlaceholder}
                    aria-label={ts.authKeyTitle}
                    autoComplete="off"
                    spellCheck={false}
                    value={authKey}
                    disabled={busy !== null}
                    onChange={(e) => setAuthKey(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") handleLoginWithKey();
                    }}
                  />
                  <button
                    type="button"
                    className="t-btn t-btn-primary"
                    disabled={busy !== null || !authKey.trim()}
                    onClick={handleLoginWithKey}
                  >
                    {busy === "login-key" ? <Loader2 className="h-4 w-4 animate-spin" /> : <KeyRound className="h-4 w-4" />}
                    {ts.authKeyLogin}
                  </button>
                </div>
              </div>
            )}
          </>
        )}
      </Section>

      {status?.installed && (
        <Section icon={<ArrowRightLeft className="h-4 w-4 text-accent" />} title={ts.exitNodeTitle}>
          <p className="text-[11px] leading-relaxed text-ink4">{ts.exitNodeHint}</p>
          <div className="space-y-2">
            <label className="flex items-start gap-3 rounded-panel border border-line bg-app p-3 cursor-pointer">
              <input
                type="radio"
                name="ts-exit-node"
                className="mt-0.5 h-4 w-4"
                checked={!status.exit_node}
                disabled={busy !== null}
                onChange={() => handleExitNode(null)}
              />
              <span className="space-y-0.5">
                <span className="block text-xs font-medium text-ink">{ts.noExitNode}</span>
                <span className="block text-[11px] text-ink4">{ts.noExitNodeDesc}</span>
              </span>
            </label>
            {exitPeers.length === 0 && (
              <div className="text-xs text-ink4">{ts.exitNodeUnavailable}</div>
            )}
            {exitPeers.map((p) => {
              const active = status.exit_node?.id === p.id || p.is_exit_node;
              return (
                <label
                  key={p.id}
                  className="flex items-start gap-3 rounded-panel border border-line bg-app p-3 cursor-pointer"
                >
                  <input
                    type="radio"
                    name="ts-exit-node"
                    className="mt-0.5 h-4 w-4"
                    checked={active}
                    disabled={busy !== null}
                    onChange={() => handleExitNode(p.id)}
                  />
                  <span className="flex-1 min-w-0 space-y-0.5">
                    <span className="flex flex-wrap items-center gap-2">
                      <span className="text-xs font-medium text-ink">{p.hostname || p.dns_name || p.id}</span>
                      <span className={`text-[10px] ${p.online ? "text-success" : "text-ink4"}`}>
                        {p.online ? ts.online : ts.offline}
                      </span>
                      {active && status.exit_node?.id === p.id && (
                        <span className="text-[10px] text-accent">{ts.currentExitNode}</span>
                      )}
                    </span>
                    <span className="block text-[11px] text-ink4 font-mono break-all">
                      {[p.os, p.ips?.[0], p.dns_name].filter(Boolean).join(" · ")}
                    </span>
                  </span>
                </label>
              );
            })}
          </div>
        </Section>
      )}

      <Section icon={<Globe2 className="h-4 w-4 text-accent" />} title={ts.prefsTitle}>
        <p className="text-[11px] leading-relaxed text-ink4">{ts.prefsHint}</p>
        {!prefs || !draft ? (
          status?.installed ? (
            <div className="text-xs text-ink4">{ts.prefsUnavailable}</div>
          ) : null
        ) : (
          <>
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              <Toggle
                label={ts.allowLan}
                desc={ts.allowLanDesc}
                checked={draft.allowLan}
                disabled={busy !== null}
                onChange={(v) => setDraftField("allowLan", v)}
              />
              <Toggle
                label={ts.advertiseExitNode}
                desc={ts.advertiseExitNodeDesc}
                checked={draft.advertiseExitNode}
                disabled={busy !== null}
                onChange={(v) => setDraftField("advertiseExitNode", v)}
              />
              <Toggle
                label={ts.acceptRoutes}
                desc={ts.acceptRoutesDesc}
                checked={draft.acceptRoutes}
                disabled={busy !== null}
                onChange={(v) => setDraftField("acceptRoutes", v)}
              />
              <Toggle
                label={ts.acceptDns}
                desc={ts.acceptDnsDesc}
                checked={draft.acceptDns}
                disabled={busy !== null}
                onChange={(v) => setDraftField("acceptDns", v)}
              />
              <Toggle
                label={ts.ssh}
                desc={ts.sshDesc}
                checked={draft.ssh}
                disabled={busy !== null}
                onChange={(v) => setDraftField("ssh", v)}
              />
              <Toggle
                label={ts.shieldsUp}
                desc={ts.shieldsUpDesc}
                checked={draft.shieldsUp}
                disabled={busy !== null}
                onChange={(v) => setDraftField("shieldsUp", v)}
              />
              <Toggle
                label={ts.unattended}
                desc={ts.unattendedDesc}
                checked={draft.unattended}
                disabled={busy !== null}
                onChange={(v) => setDraftField("unattended", v)}
              />
            </div>
            <div className="rounded-panel border border-line bg-app p-3 space-y-1.5">
              <label className="block text-xs font-medium text-ink" htmlFor="ts-advertise-routes">
                {ts.advertiseRoutes}
              </label>
              <input
                id="ts-advertise-routes"
                type="text"
                className="w-full rounded-panel border border-line bg-surface px-3 py-1.5 font-mono text-xs text-ink outline-none focus:border-accent"
                placeholder={ts.advertiseRoutesPlaceholder}
                value={draft.advertiseRoutes}
                disabled={busy !== null}
                onChange={(e) => setDraftField("advertiseRoutes", e.target.value)}
              />
              <div className="text-[11px] text-ink4">{ts.advertiseRoutesDesc}</div>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                className="t-btn t-btn-primary"
                disabled={busy !== null || !draftDirty}
                onClick={() => void savePrefs()}
              >
                {busy === "save" ? <Loader2 className="h-4 w-4 animate-spin" /> : <Save className="h-4 w-4" />}
                {busy === "save" ? ts.saving : ts.savePrefs}
              </button>
              {draftDirty && <span className="text-[11px] text-ink4">{ts.noChanges}</span>}
            </div>
          </>
        )}
      </Section>

      <Section icon={<Terminal className="h-4 w-4 text-accent" />} title={ts.clientTitle}>
        <p className="text-[11px] leading-relaxed text-ink4">{ts.clientHint}</p>
        <div className="flex flex-wrap items-center gap-2">
          <button type="button" className="t-btn t-btn-ghost" onClick={() => void handleOpenClient()}>
            <Terminal className="h-4 w-4" />
            {ts.openClient}
          </button>
          <button type="button" className="t-btn t-btn-ghost" onClick={() => void handleOpenAdmin()}>
            <ExternalLink className="h-4 w-4" />
            {ts.openAdmin}
          </button>
        </div>
      </Section>

      <Section icon={<RefreshCw className="h-4 w-4 text-accent" />} title={ts.updateTitle}>
        {!update ? (
          <div className="text-xs text-ink4">{ts.updateUnavailable}</div>
        ) : (
          <>
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              <Row label={ts.installedVersion} value={update.installed_version ?? "—"} mono />
              <Row label={ts.latestVersion} value={update.latest_version ?? "—"} mono />
              <Row
                label={ts.lastCheck}
                value={update.last_check ? formatEpoch(update.last_check) : ts.neverChecked}
              />
              <Row
                label=""
                value={
                  <span className={update.update_available ? "text-accent" : "text-success"}>
                    {update.update_available ? ts.updateAvailable : ts.upToDate}
                  </span>
                }
              />
            </div>
            {update.last_error && (
              <div className="text-xs text-danger break-words">
                {ts.updateError}: {update.last_error}
              </div>
            )}
            {updateError && updateError !== update.last_error && (
              <div className="text-xs text-danger break-words">{updateError}</div>
            )}
            <Toggle
              label={ts.autoUpdate}
              checked={update.auto_update}
              disabled={updateBusy}
              onChange={(v) => void toggleAutoUpdate(v)}
            />
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                className="t-btn t-btn-ghost"
                disabled={updateBusy}
                onClick={() => void checkUpdate()}
              >
                {updateBusy && !update.update_available ? (
                  <Loader2 className="h-4 w-4 animate-spin" />
                ) : (
                  <RefreshCw className="h-4 w-4" />
                )}
                {updateBusy ? ts.checking : ts.checkUpdate}
              </button>
              {update.update_available && (
                <button
                  type="button"
                  className="t-btn t-btn-primary"
                  disabled={updateBusy}
                  onClick={() => void installUpdate()}
                >
                  {updateBusy ? <Loader2 className="h-4 w-4 animate-spin" /> : <Power className="h-4 w-4" />}
                  {updateBusy ? ts.installing : ts.installUpdate}
                </button>
              )}
            </div>
          </>
        )}
      </Section>
      <p className="px-1 pb-2 text-[11px] leading-relaxed text-[var(--text-muted)]">
        {ts.trademarkNotice}
      </p>
    </div>
  );
};

function cleanRoutes(raw: string): string {
  return raw
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean)
    .join(",");
}
