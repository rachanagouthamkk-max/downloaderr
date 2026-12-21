// Sign in: connect Google and Microsoft accounts, and — once per install —
// paste the app keys that Google and Microsoft require before anyone can
// sign in. Keys are saved in Downloaderr's data folder and used at once.

import { useEffect, useState, type ReactNode } from "react";

import { api, errorMessage } from "../lib/api";
import type { CredentialSetup, CredentialsInput, HelpPage, Provider } from "../lib/types";
import { pushToast, store, useStore } from "../state/store";
import { PROVIDER_NAME, ProviderBadge } from "./DownloadTaskCard";
import { CloseIcon, ExternalIcon } from "./Icons";

interface Props {
  onClose: () => void;
  /** Provider to open the key setup for straight away (e.g. after a link needed sign-in). */
  focus?: Provider | null;
}

const PROVIDERS: Provider[] = ["google", "onedrive"];

function HelpLink({ page, children }: { page: HelpPage; children: ReactNode }) {
  return (
    <button
      type="button"
      className="pill-button small-pill"
      onClick={() =>
        void api
          .openHelp(page)
          .catch((e) => pushToast({ kind: "error", level: "error", title: "Couldn't open the browser", message: errorMessage(e) }))
      }
    >
      {children}
      <ExternalIcon size={13} />
    </button>
  );
}

function Field({
  label,
  hint,
  value,
  onChange,
  placeholder,
  secret,
  id,
}: {
  label: string;
  hint?: string;
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  secret?: boolean;
  id: string;
}) {
  return (
    <label className="key-field" htmlFor={id}>
      <span className="key-label">{label}</span>
      <input
        id={id}
        type={secret ? "password" : "text"}
        value={value}
        placeholder={placeholder}
        spellCheck={false}
        autoComplete="off"
        autoCapitalize="off"
        onChange={(e) => onChange(e.target.value)}
      />
      {hint && <span className="setting-hint">{hint}</span>}
    </label>
  );
}

function GoogleSteps() {
  return (
    <ol className="setup-steps">
      <li>
        In Google Cloud Console, create a project and turn on the <b>Google Drive API</b> (APIs &amp; Services → Library).
      </li>
      <li>
        Set up the <b>OAuth consent screen</b>: choose <b>External</b>, add the <code>drive.readonly</code> scope, and add
        your own Google address under <b>Test users</b>.
      </li>
      <li>
        Go to <b>Clients → Create client</b>, choose <b>Desktop app</b>, then copy the <b>Client ID</b> and{" "}
        <b>Client secret</b> into the boxes below.
      </li>
      <li>
        Optional: <b>Credentials → Create credentials → API key</b>, so public "Anyone with the link" files open without
        signing in.
      </li>
    </ol>
  );
}

function MicrosoftSteps() {
  return (
    <ol className="setup-steps">
      <li>
        In the Microsoft Entra admin center, open <b>App registrations → New registration</b>. Choose{" "}
        <b>Accounts in any organizational directory and personal Microsoft accounts</b>.
      </li>
      <li>
        Redirect URI: <b>Public client/native (mobile &amp; desktop)</b> with the value <code>http://localhost</code>, then{" "}
        <b>Register</b>.
      </li>
      <li>
        <b>Authentication</b> → turn on <b>Allow public client flows</b> → Save.
      </li>
      <li>
        <b>API permissions</b> → Microsoft Graph → Delegated: add <code>Files.Read.All</code>, <code>User.Read</code> and{" "}
        <code>offline_access</code>.
      </li>
      <li>
        Copy the <b>Application (client) ID</b> from the Overview page into the box below.
      </li>
    </ol>
  );
}

function KeySetup({
  provider,
  setup,
  canCancel,
  onSaved,
  onCancel,
}: {
  provider: Provider;
  setup: CredentialSetup | null;
  canCancel: boolean;
  onSaved: () => void;
  onCancel: () => void;
}) {
  const google = provider === "google";
  const [clientId, setClientId] = useState("");
  const [secret, setSecret] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [tenant, setTenant] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setClientId((google ? setup?.googleClientId : setup?.microsoftClientId) ?? "");
    setTenant(setup?.microsoftTenant ?? "");
  }, [google, setup]);

  const secretSaved = !!setup?.googleClientSecretSaved;
  const keySaved = !!setup?.googleApiKeySaved;
  const canSave = clientId.trim() !== "" && (!google || secret.trim() !== "" || secretSaved) && !saving;

  const save = async () => {
    setSaving(true);
    setError(null);
    const input: CredentialsInput = google
      ? {
          googleClientId: clientId,
          ...(secret.trim() ? { googleClientSecret: secret } : {}),
          ...(apiKey.trim() ? { googleApiKey: apiKey } : {}),
        }
      : { microsoftClientId: clientId, microsoftTenant: tenant };
    try {
      const status = await api.saveCredentials(input);
      store.set({ credentials: status });
      pushToast({
        kind: "account",
        level: "success",
        title: `${PROVIDER_NAME[provider]} sign-in is ready`,
        message: "You can sign in now.",
      });
      onSaved();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="key-setup">
      <div className="key-setup-title">One-time setup</div>
      <p className="key-setup-intro">
        {google
          ? "Google only lets apps it knows about sign people in, so Downloaderr needs its own free app key from Google. It takes about 10 minutes, once."
          : "Microsoft only lets registered apps sign people in, so Downloaderr needs its own free app ID from Microsoft. It takes about 5 minutes, once."}
      </p>
      {google ? <GoogleSteps /> : <MicrosoftSteps />}
      <div className="key-links">
        <HelpLink page={google ? "google-console" : "microsoft-portal"}>
          {google ? "Open Google Cloud Console" : "Open Microsoft Entra"}
        </HelpLink>
        <HelpLink page={google ? "google-guide" : "microsoft-guide"}>Detailed guide</HelpLink>
      </div>
      {google ? (
        <>
          <Field
            id="google-client-id"
            label="Client ID"
            value={clientId}
            onChange={setClientId}
            placeholder="1234567890-abc….apps.googleusercontent.com"
          />
          <Field
            id="google-client-secret"
            label="Client secret"
            value={secret}
            onChange={setSecret}
            placeholder={secretSaved ? "Saved (paste a new one to replace it)" : "GOCSPX-…"}
            secret
          />
          <Field
            id="google-api-key"
            label="API key (optional)"
            hint="Lets public “Anyone with the link” files open without signing in."
            value={apiKey}
            onChange={setApiKey}
            placeholder={keySaved ? "Saved (paste a new one to replace it)" : "AIza…"}
            secret
          />
        </>
      ) : (
        <>
          <Field
            id="ms-client-id"
            label="Application (client) ID"
            value={clientId}
            onChange={setClientId}
            placeholder="1a2b3c4d-1234-5678-9abc-1234567890ab"
          />
          <Field
            id="ms-tenant"
            label="Tenant (optional)"
            hint="Leave empty to allow personal, work and school accounts."
            value={tenant}
            onChange={setTenant}
            placeholder="common"
          />
        </>
      )}
      {error && (
        <div className="key-error" role="alert">
          {error}
        </div>
      )}
      <div className="key-actions">
        {canCancel && (
          <button type="button" className="pill-button" onClick={onCancel} disabled={saving}>
            Cancel
          </button>
        )}
        <button type="button" className="pill-button primary" disabled={!canSave} onClick={() => void save()}>
          {saving && <span className="spinner small" />}
          Save and turn on sign-in
        </button>
      </div>
    </div>
  );
}

export function SignInPanel({ onClose, focus }: Props) {
  const accounts = useStore((s) => s.accounts);
  const credentials = useStore((s) => s.credentials);
  const [setup, setSetup] = useState<CredentialSetup | null>(null);
  const [editing, setEditing] = useState<Provider | null>(null);
  const [connecting, setConnecting] = useState<Provider | null>(null);

  const loadSetup = () =>
    api
      .credentialSetup()
      .then(setSetup)
      .catch(() => setSetup(null));

  useEffect(() => {
    void loadSetup();
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  useEffect(() => {
    if (!focus) return;
    document.getElementById(`signin-${focus}`)?.scrollIntoView({ block: "start" });
  }, [focus]);

  const configured = (p: Provider) => (p === "google" ? !!credentials?.google : !!credentials?.microsoft);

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

  return (
    <div className="overlay right" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <aside className="panel" role="dialog" aria-modal="true" aria-labelledby="signin-title">
        <div className="panel-head">
          <h2 id="signin-title">Sign in</h2>
          <button type="button" className="icon-button" aria-label="Close sign in" onClick={onClose}>
            <CloseIcon />
          </button>
        </div>
        <div className="panel-body">
          <p className="signin-intro">
            Sign in to download files that are shared with you or kept in your own Drive or OneDrive. Downloaderr only asks
            for read-only access and never sees your password.
          </p>
          {PROVIDERS.map((p) => {
            const mine = accounts.filter((a) => a.provider === p);
            const ready = configured(p);
            const showSetup = !ready || editing === p;
            return (
              <section className="settings-section signin-section" key={p} id={`signin-${p}`}>
                <div className="signin-head">
                  <ProviderBadge provider={p} />
                  <div className="signin-name">{p === "google" ? "Google Drive" : "OneDrive and SharePoint"}</div>
                </div>
                {mine.map((a) => (
                  <div className="account-row" key={a.id}>
                    <div className="who">
                      <div>{a.displayName ?? a.email}</div>
                      <div className="setting-hint">{a.email}</div>
                    </div>
                    <button type="button" className="pill-button" onClick={() => void disconnect(a.id)}>
                      Disconnect
                    </button>
                  </div>
                ))}
                {ready && editing !== p && (
                  <div className="signin-actions">
                    <button
                      type="button"
                      className="pill-button primary large"
                      disabled={connecting !== null}
                      onClick={() => void connect(p)}
                    >
                      {connecting === p && <span className="spinner small" />}
                      {connecting === p
                        ? "Finish signing in in your browser…"
                        : mine.length > 0
                          ? `Add another ${p === "google" ? "Google" : "Microsoft"} account`
                          : `Sign in with ${p === "google" ? "Google" : "Microsoft"}`}
                    </button>
                    <button type="button" className="text-button" onClick={() => setEditing(p)}>
                      Change app keys
                    </button>
                  </div>
                )}
                {showSetup && (
                  <KeySetup
                    provider={p}
                    setup={setup}
                    canCancel={ready}
                    onCancel={() => setEditing(null)}
                    onSaved={() => {
                      setEditing(null);
                      void loadSetup();
                    }}
                  />
                )}
              </section>
            );
          })}
        </div>
      </aside>
    </div>
  );
}
