import { afterEach, describe, expect, it, vi } from "vitest";

import { applyTheme, cachedTheme, resolveTheme, watchSystemTheme } from "../lib/theme";

function mockSystem(dark: boolean) {
  const listeners: Array<() => void> = [];
  const mql = {
    matches: dark,
    addEventListener: (_: string, l: () => void) => listeners.push(l),
    removeEventListener: vi.fn(),
  };
  vi.stubGlobal("matchMedia", vi.fn(() => mql));
  window.matchMedia = globalThis.matchMedia;
  return { mql, fire: () => listeners.forEach((l) => l()) };
}

afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("theme", () => {
  it("resolves explicit themes", () => {
    mockSystem(true);
    expect(resolveTheme("light")).toBe("light");
    expect(resolveTheme("dark")).toBe("dark");
  });

  it("follows the system theme", () => {
    const sys = mockSystem(true);
    expect(resolveTheme("system")).toBe("dark");
    sys.mql.matches = false;
    expect(resolveTheme("system")).toBe("light");
  });

  it("applies the data-theme attribute and remembers the choice", () => {
    mockSystem(false);
    applyTheme("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(cachedTheme()).toBe("dark");
    applyTheme("system");
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(cachedTheme()).toBe("system");
  });

  it("notifies when the system theme changes", () => {
    const sys = mockSystem(false);
    const cb = vi.fn();
    watchSystemTheme(cb);
    sys.fire();
    expect(cb).toHaveBeenCalledTimes(1);
  });
});
