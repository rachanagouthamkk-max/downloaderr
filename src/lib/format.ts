// Formatting helpers for sizes, speeds, times and paths.

const UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];

/** Decimal units, matching how drives and the OS report capacity. */
export function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return "—";
  const negative = bytes < 0;
  let v = Math.abs(bytes);
  let i = 0;
  while (v >= 1000 && i < UNITS.length - 1) {
    v /= 1000;
    i++;
  }
  const digits = i === 0 ? 0 : v >= 100 ? 0 : 1;
  const text = `${v.toFixed(digits).replace(/\.0$/, "")} ${UNITS[i]}`;
  return negative ? `−${text}` : text;
}

export function formatSpeed(bytesPerSec: number): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec < 1) return "0 KB/s";
  return `${formatBytes(bytesPerSec)}/s`;
}

/** "ETA 16 min" style (task level) or "3 min 15 sec remaining" (verbose). */
export function formatEta(seconds: number | null | undefined, verbose = false): string {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds)) {
    return verbose ? "Estimating time…" : "ETA —";
  }
  const s = Math.max(0, Math.round(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  let text: string;
  if (verbose) {
    if (h > 0) text = `${h} hr ${m} min`;
    else if (m > 0) text = `${m} min ${sec} sec`;
    else text = `${sec} sec`;
    return `${text} remaining`;
  }
  if (h > 0) text = m > 0 ? `${h} hr ${m} min` : `${h} hr`;
  else if (m > 0) text = `${m} min`;
  else text = `${Math.max(sec, 1)} sec`;
  return `ETA ${text}`;
}

/** Floor of the byte percentage, clamped to 0–100. */
export function percentOf(downloaded: number, total: number | null | undefined): number | null {
  if (!total || total <= 0) return null;
  return Math.min(100, Math.max(0, (downloaded / total) * 100));
}

/** Shortens long paths in the middle: "/Volumes/SSD/…/Day 1/Clips". */
export function middleTruncate(text: string, max = 56): string {
  if (text.length <= max) return text;
  const keep = max - 1;
  const head = Math.ceil(keep * 0.45);
  const tail = keep - head;
  return `${text.slice(0, head)}…${text.slice(text.length - tail)}`;
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}
