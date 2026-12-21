import { resolveTheme } from "../lib/theme";
import type { ThemeSetting } from "../lib/types";
import { MoonIcon, SunIcon } from "./Icons";

interface Props {
  theme: ThemeSetting;
  onChange: (theme: ThemeSetting) => void;
}

/** Header toggle: flips between light and dark. "System" lives in Settings. */
export function ThemeToggle({ theme, onChange }: Props) {
  const current = resolveTheme(theme);
  const next = current === "dark" ? "light" : "dark";
  return (
    <button
      type="button"
      className="icon-button"
      aria-label={`Switch to ${next} mode`}
      data-tip={`${next === "dark" ? "Dark" : "Light"} mode`}
      onClick={() => onChange(next)}
    >
      {current === "dark" ? <SunIcon /> : <MoonIcon />}
    </button>
  );
}
