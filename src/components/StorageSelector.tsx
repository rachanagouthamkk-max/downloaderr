// Destination picker with live drive information (name, type, free space,
// space needed and what's left after the download).

import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";

import { api, errorMessage } from "../lib/api";
import { formatBytes, middleTruncate } from "../lib/format";
import type { StorageInfo } from "../lib/types";
import { AlertIcon, CheckCircleIcon, DriveIcon } from "./Icons";

/** Polls storage information for a destination (every 5 s while shown). */
export function useStorageInfo(path: string | null, selectedBytes: number): StorageInfo | null {
  const [info, setInfo] = useState<StorageInfo | null>(null);
  useEffect(() => {
    if (!path) {
      setInfo(null);
      return;
    }
    let alive = true;
    const load = () =>
      api
        .storageInfo(path, selectedBytes)
        .then((i) => alive && setInfo(i))
        .catch(() => alive && setInfo(null));
    load();
    const timer = setInterval(load, 5000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [path, selectedBytes]);
  return info;
}

export async function chooseFolder(current: string | null): Promise<string | null> {
  try {
    const picked = await open({
      directory: true,
      multiple: false,
      title: "Choose download folder",
      defaultPath: current ?? undefined,
    });
    return typeof picked === "string" ? picked : null;
  } catch (e) {
    console.error(errorMessage(e));
    return null;
  }
}

function UsageBar({ info }: { info: StorageInfo }) {
  const v = info.volume;
  const p = info.projection;
  if (!v || v.total <= 0) return null;
  const used = Math.max(0, v.total - v.available);
  const pending = p ? p.queued + p.selected : 0;
  const fits = Math.min(pending, v.available);
  const over = Math.max(0, pending - v.available);
  const pct = (n: number) => `${Math.min(100, (n / v.total) * 100)}%`;
  return (
    <div className="usage-bar" aria-hidden="true">
      <div className="usage-used" style={{ width: pct(used) }} />
      <div className="usage-selected" style={{ width: pct(fits) }} />
      {over > 0 && <div className="usage-over" style={{ width: pct(Math.min(over, v.total * 0.05)) }} />}
    </div>
  );
}

interface StripProps {
  destination: string | null;
  onChange: (path: string) => void;
}

/** Compact destination strip shown under the link bar. */
export function StorageSelector({ destination, onChange }: StripProps) {
  const info = useStorageInfo(destination, 0);
  const v = info?.volume;
  const pick = async () => {
    const p = await chooseFolder(destination);
    if (p) onChange(p);
  };
  return (
    <section className="column">
      <div className="destination">
        <div className="drive-icon">
          <DriveIcon size={20} />
        </div>
        <div className="destination-text">
          <div className="eyebrow">Download to</div>
          <div className="destination-path" title={destination ?? undefined}>
            {destination ? middleTruncate(info?.path ?? destination, 70) : "Choose a folder for your downloads"}
          </div>
        </div>
        {v && (
          <div className="destination-drive">
            <div className="drive-line">
              <strong>{v.label}</strong> · {v.kindLabel} · {formatBytes(v.available)} free
            </div>
            <UsageBar info={info!} />
          </div>
        )}
        {destination && info && !info.exists && (
          <div className="drive-line" style={{ color: "var(--danger)" }}>
            Not connected
          </div>
        )}
        <button type="button" className="pill-button" onClick={pick}>
          {destination ? "Change" : "Choose folder"}
        </button>
      </div>
    </section>
  );
}

interface SummaryProps {
  destination: string | null;
  selectedBytes: number;
  unknownSizes: number;
  onChange: (path: string) => void;
}

/** Storage check shown before adding a download. */
export function StorageSummary({ destination, selectedBytes, unknownSizes, onChange }: SummaryProps) {
  const info = useStorageInfo(destination, selectedBytes);
  const v = info?.volume;
  const p = info?.projection;
  const pick = async () => {
    const path = await chooseFolder(destination);
    if (path) onChange(path);
  };

  if (!destination) {
    return (
      <div>
        <div className="storage-verdict bad">
          <AlertIcon size={15} /> Choose where to save these files.
        </div>
        <button type="button" className="pill-button" style={{ marginTop: 10 }} onClick={pick}>
          Choose folder
        </button>
      </div>
    );
  }

  return (
    <div>
      <div className="storage-card">
        <div className="drive-icon">
          <DriveIcon size={20} />
        </div>
        <div style={{ minWidth: 0 }}>
          <div className="destination-path" title={info?.path ?? destination}>
            {v ? `${v.label} · ${v.kindLabel}` : "Destination"}
          </div>
          <div className="drive-line" style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
            {middleTruncate(info?.path ?? destination, 64)}
          </div>
        </div>
        <button type="button" className="pill-button" onClick={pick}>
          Change
        </button>
      </div>
      {v && p && (
        <div style={{ marginTop: 12 }}>
          <div className="storage-grid">
            <span>
              Available
              <strong>{formatBytes(v.available)}</strong>
            </span>
            <span>
              Required
              <strong>
                {formatBytes(p.selected + p.queued)}
                {unknownSizes > 0 ? "+" : ""}
              </strong>
            </span>
            <span>
              Remaining after
              <strong style={p.remainingAfter < 0 ? { color: "var(--danger)" } : undefined}>
                {formatBytes(p.remainingAfter)}
              </strong>
            </span>
          </div>
          <div style={{ marginTop: 10 }}>
            <UsageBar info={info!} />
          </div>
          <div className={p.enough ? "storage-verdict" : "storage-verdict bad"}>
            {p.enough ? <CheckCircleIcon size={15} /> : <AlertIcon size={15} />}
            {p.enough
              ? "Enough storage available"
              : "Not enough storage. The download will wait until space is freed."}
            {p.queued > 0 && <span> · includes {formatBytes(p.queued)} for other queued downloads</span>}
          </div>
        </div>
      )}
      {info && !info.exists && (
        <div className="storage-verdict bad">
          <AlertIcon size={15} /> This folder isn't available. Is the drive connected?
        </div>
      )}
    </div>
  );
}
