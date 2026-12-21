// Settings: appearance, download behaviour, accounts, storage and general.

import { useEffect, useState, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";

import { api, errorMessage } from "../lib/api";
import { formatBytes, middleTruncate } from "../lib/format";
import type { Provider, Settings, ThemeSetting, VolumeInfo } from "../lib/types";
import { pushToast, store, useStore } from "../state/store";
import { PROVIDER_NAME, ProviderBadge } from "./DownloadTaskCard";
import { CloseIcon, MonitorIcon, MoonIcon, SunIcon } from "./Icons";
import { chooseFolder } from "./StorageSelector";

function Row({ label, hint, children, disabled }: { label: string; hint?: string; children: ReactNode; disabled?: boolean }) {
  return (
    <div className={disabled ? "setting-row disabled" : "setting-row"}>
      <div>
        <div className="setting-label">{label}</div>
        {hint && <div className="setting-hint">{hint}</div>}
      </div>
      {children}
    </div>
  );
}

function Switch({ on, onChange, label }: { on: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      className={on ? "switch on" : "switch"}
      onClick={() => onChange(!on)}
    />
  );
}

function Stepper({
  value,
  min,
  max,
  onChange,
  label,
  disabled,
}: {
  value: number;
  min: number;
  max: number;
  onChange: (v: number) => void;
  label: string;
  disabled?: boolean;
}) {
  const set = (v: number) => onChange(Math.max(min, Math.min(max, Math.round(v))));
  return (
    <div className="stepper" aria-label={label}>
      <button type="button" aria-label={`Decrease ${label}`} disabled={disabled} onClick={() => set(value - 1)}>
        −
      </button>
      <input
        type="number"
        value={value}
        min={min}
        max={max}
        disabled={disabled}
        aria-label={label}
        onChange={(e) => set(Number(e.target.value) || min)}
      />
      <button type="button" aria-label={`Increase ${label}`} disabled={disabled} onClick={() => set(value + 1)}>
        +
      </button>
    </div>
  );
}

function Segmented<T extends string>({
  value,
  options,
  onChange,
  label,
}: {
  value: T;
  options: { value: T; label: string; icon?: ReactNode }[];
  onChange: (v: T) => void;
  label: string;
}) {
  return (
    <div className="segmented" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={value === o.value}
          className={value === o.value ? "active" : ""}
          onClick={() => onChange(o.value)}
        >
          {o.icon}
          {o.label}
        </button>
      ))}
    </div>
  );
}

interface Props {
  onClose: () => void;
  onThemeChange: (t: ThemeSetting) => void;
}

export function SettingsPanel({ onClose, onThemeChange }: Props) {
  const settings = useStore((s) => s.settings);
  const accounts = useStore((s) => s.accounts);
  const credentials = useStore((s) => s.credentials);
  const [volumes, setVolumes] = useState<VolumeInfo[]>([]);
  const [version, setVersion] = useState("");
  const [connecting, setConnecting] = useState<Provider | null>(null);

  useEffect(() => {
    api.listVolumes().then(setVolumes).catch(() => setVolumes([]));
    getVersion().then(setVersion).catch(() => setVersion(""));
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const save = (patch: Partial<Settings>) => {
    const next = { ...settings, ...patch };
    store.set({ settings: next });
    api
      .updateSettings(next)
      .then((saved) => store.set({ settings: saved }))
      .catch((e) => pushToast({ kind: "error", level: "error", title: "Couldn't save settings", message: errorMessage(e) }));
  };

  const connect = async (provider: Provider) => {
    setConnecting(provider);
    try {
      const account = await api.connectAccount(provider);
      store.set({ accounts: await api.listAccounts() });
      pushToast({
        kind: "account",
        level: "success",
        title: `${PROVIDER_NAME[provider]} connected`,
        message: `Signed in as ${account.email}.`,
      });
    } catch (e) {
      pushToast({ kind: "error", level: "error", title: "Sign-in failed", message: errorMessage(e) });
    } finally {
      setConnecting(null);
    }
  };

  const disconnect = async (id: string) => {
    try {
      await api.disconnectAccount(id);
      store.set({ accounts: await api.listAccounts() });
    } catch (e) {
      pushToast({ kind: "error", level: "error", title: "Couldn't disconnect", message: errorMessage(e) });
    }
  };

  const speedMb = settings.speedLimitKib / 1024;

  return (
    <div className="overlay right" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <aside className="panel" role="dialog" aria-modal="true" aria-labelledby="settings-title">
        <div className="panel-head">
          <h2 id="settings-title">Settings</h2>
          <button type="button" className="icon-button" aria-label="Close settings" onClick={onClose}>
            <CloseIcon />
          </button>
        </div>
        <div className="panel-body">
          <section className="settings-section">
            <h3>Appearance</h3>
            <Row label="Theme">
              <Segmented<ThemeSetting>
                label="Theme"
                value={settings.theme}
                onChange={(t) => {
                  onThemeChange(t);
                }}
                options={[
                  { value: "light", label: "Light", icon: <SunIcon size={14} /> },
                  { value: "dark", label: "Dark", icon: <MoonIcon size={14} /> },
                  { value: "system", label: "System", icon: <MonitorIcon size={14} /> },
                ]}
              />
            </Row>
          </section>

          <section className="settings-section">
            <h3>Downloads</h3>
            <Row
              label="Default download folder"
              hint={settings.defaultDestination ? middleTruncate(settings.defaultDestination, 44) : "Not set"}
            >
              <button
                type="button"
                className="pill-button"
                onClick={async () => {
                  const p = await chooseFolder(settings.defaultDestination);
                  if (p) save({ defaultDestination: p });
                }}
              >
                Change
              </button>
            </Row>
            <Row
              label="Download mode"
              hint={
                settings.mode === "sequential"
                  ? "One task at a time, in queue order."
                  : "Several tasks at once, highest priority first."
              }
            >
              <Segmented
                label="Download mode"
                value={settings.mode}
                onChange={(mode) => save({ mode })}
                options={[
                  { value: "sequential", label: "Sequential" },
                  { value: "parallel", label: "Parallel" },
                ]}
              />
            </Row>
            <Row label="Simultaneous tasks" hint="Parallel mode only." disabled={settings.mode === "sequential"}>
              <Stepper
                label="Simultaneous tasks"
                value={settings.maxTasks}
                min={1}
                max={8}
                disabled={settings.mode === "sequential"}
                onChange={(v) => save({ maxTasks: v })}
              />
            </Row>
            <Row label="Files at once per task">
              <Stepper
                label="Files at once per task"
                value={settings.maxFilesPerTask}
                min={1}
                max={8}
                onChange={(v) => save({ maxFilesPerTask: v })}
              />
            </Row>
            <Row label="Files at once in total">
              <Stepper
                label="Files at once in total"
                value={settings.maxTotalFiles}
                min={1}
                max={16}
                onChange={(v) => save({ maxTotalFiles: v })}
              />
            </Row>
            <Row label="Speed limit" hint={speedMb > 0 ? `${speedMb.toFixed(speedMb < 10 ? 1 : 0)} MB/s` : "Unlimited"}>
              <Stepper
                label="Speed limit in MB per second (0 means unlimited)"
                value={Math.round(speedMb)}
                min={0}
                max={1000}
                onChange={(v) => save({ speedLimitKib: v * 1024 })}
              />
            </Row>
            <Row label="Automatic retries" hint="Failed transfers retry with increasing delays.">
              <Stepper
                label="Automatic retries"
                value={settings.retryAttempts}
                min={0}
                max={20}
                onChange={(v) => save({ retryAttempts: v })}
              />
            </Row>
            <Row label="Resume automatically" hint="After the network, drive or free space comes back.">
              <Switch label="Resume automatically" on={settings.autoResume} onChange={(v) => save({ autoResume: v })} />
            </Row>
            <Row label="Desktop notifications" hint="Completions, problems and cleanups.">
              <Switch label="Desktop notifications" on={settings.notifications} onChange={(v) => save({ notifications: v })} />
            </Row>
          </section>

          <section className="settings-section">
            <h3>Accounts</h3>
            {accounts.length === 0 && <div className="note">No accounts connected yet.</div>}
            {accounts.map((a) => (
              <div className="account-row" key={a.id}>
                <ProviderBadge provider={a.provider} />
                <div className="who">
                  <div>{a.displayName ?? a.email}</div>
                  <div className="setting-hint">
                    {PROVIDER_NAME[a.provider]} · {a.email}
                  </div>
                </div>
                <button type="button" className="pill-button" onClick={() => void disconnect(a.id)}>
                  Disconnect
                </button>
              </div>
            ))}
            {(["google", "onedrive"] as Provider[]).map((p) => {
              const configured = p === "google" ? credentials?.google : credentials?.microsoft;
              return (
                <Row
                  key={p}
                  label={p === "google" ? "Connect Google account" : "Connect Microsoft account"}
                  hint={
                    configured === false
                      ? "Sign-in isn't set up in this build (see the setup guide)."
                      : p === "google"
                        ? "Read-only access to Drive files you choose to download."
                        : "Read-only access to OneDrive and SharePoint files."
                  }
                  disabled={configured === false}
                >
                  <button
                    type="button"
                    className="pill-button"
                    disabled={configured === false || connecting !== null}
                    onClick={() => void connect(p)}
                  >
                    {connecting === p && <span className="spinner small" />}
                    {connecting === p ? "Waiting for browser…" : "Connect"}
                  </button>
                </Row>
              );
            })}
            {credentials && !credentials.googlePublicLinks && (
              <div className="note">
                Public Google Drive links need either a signed-in account or a Google API key in this build.
              </div>
            )}
          </section>

          <section className="settings-section">
            <h3>Storage</h3>
            <Row label="Free-space safety reserve" hint="Downloads pause before a drive gets this full.">
              <Stepper
                label="Free-space safety reserve in GB"
                value={Math.round(settings.reserveMib / 1024)}
                min={0}
                max={500}
                onChange={(v) => save({ reserveMib: v * 1024 })}
              />
            </Row>
            {volumes.map((v) => (
              <div className="volume-row" key={v.id}>
                <div className="line">
                  <span>
                    {v.label} <span style={{ color: "var(--text-tertiary)" }}>· {v.kindLabel}</span>
                  </span>
                  <span>
                    {formatBytes(v.available)} free of {formatBytes(v.total)}
                  </span>
                </div>
                <div className="usage-bar">
                  <div
                    className="usage-selected"
                    style={{ width: `${v.total > 0 ? ((v.total - v.available) / v.total) * 100 : 0}%` }}
                  />
                </div>
              </div>
            ))}
          </section>

          <section className="settings-section">
            <h3>General</h3>
            <Row
              label="Restore previous download queue on startup"
              hint="When off, unfinished downloads are kept but stay paused until you resume them."
            >
              <Switch
                label="Restore previous download queue on startup"
                on={settings.restoreQueue}
                onChange={(v) => save({ restoreQueue: v })}
              />
            </Row>
            <Row label="Show completed tasks">
              <Switch label="Show completed tasks" on={settings.showCompleted} onChange={(v) => save({ showCompleted: v })} />
            </Row>
            <Row label="Version">
              <span className="setting-hint">{version ? `Downloaderr ${version}` : "Downloaderr"}</span>
            </Row>
          </section>
        </div>
      </aside>
    </div>
  );
}
