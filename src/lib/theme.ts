// Theme handling: light, dark, or following the operating system.

import type { ThemeSetting } from "./types";

const STORAGE_KEY = "downloaderr.theme";
const query = () =>
  typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia("(prefers-color-scheme: dark)")
    : null;

export function systemTheme(): "light" | "dark" {
  return query()?.matches ? "dark" : "light";
}

export function resolveTheme(setting: ThemeSetting): "light" | "dark" {
  return setting === "system" ? systemTheme() : setting;
}

export function applyTheme(setting: ThemeSetting): void {
  document.documentElement.dataset.theme = resolveTheme(setting);
  try {
    localStorage.setItem(STORAGE_KEY, setting);
  } catch {
    // Storage can be unavailable; the setting is also saved by the backend.
  }
}

/** Theme remembered from the last run, applied before React renders. */
export function cachedTheme(): ThemeSetting {
  try {
    const v = localStorage.getItem(STORAGE_KEY);
    if (v === "light" || v === "dark" || v === "system") return v;
  } catch {
    // ignore
  }
  return "system";
}

/** Calls `onChange` whenever the OS switches between light and dark. */
export function watchSystemTheme(onChange: () => void): () => void {
  const q = query();
  if (!q) return () => {};
  q.addEventListener("change", onChange);
  return () => q.removeEventListener("change", onChange);
}
