import type { NetworkState, ThemeSetting } from "../lib/types";
import { LogoMark, SlidersIcon, UserIcon } from "./Icons";
import { ThemeToggle } from "./ThemeToggle";

interface Props {
  network: NetworkState;
  theme: ThemeSetting;
  onThemeChange: (t: ThemeSetting) => void;
  onOpenSettings: () => void;
  onOpenSignIn: () => void;
  accountCount: number;
}

export function Header({ network, theme, onThemeChange, onOpenSettings, onOpenSignIn, accountCount }: Props) {
  const degraded = network.online && (!network.google || !network.onedrive);
  const label = !network.online
    ? "Offline"
    : degraded
      ? `${!network.google ? "Google Drive" : "OneDrive"} unreachable`
      : "Online";
  return (
    <header className="column header">
      <div className="brand">
        <div className="brand-mark">
          <LogoMark />
        </div>
        <span className="brand-name">Downloaderr</span>
      </div>
      <div className="header-actions">
        <div
          className={network.online && !degraded ? "net-status" : "net-status offline"}
          role="status"
          aria-live="polite"
          title={label}
        >
          <span className="net-dot" />
          <span className="net-label">{label}</span>
        </div>
        <button
          type="button"
          className={accountCount === 0 ? "pill-button primary signin-button" : "pill-button signin-button"}
          onClick={onOpenSignIn}
          aria-label={accountCount === 0 ? "Sign in" : `Accounts (${accountCount} connected)`}
        >
          <UserIcon size={15} />
          {accountCount === 0 ? "Sign in" : accountCount === 1 ? "1 account" : `${accountCount} accounts`}
        </button>
        <ThemeToggle theme={theme} onChange={onThemeChange} />
        <button type="button" className="icon-button" aria-label="Settings" data-tip="Settings" onClick={onOpenSettings}>
          <SlidersIcon />
        </button>
      </div>
    </header>
  );
}
