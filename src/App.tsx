import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { CancelConfirmationDialog, type CancelTarget } from "./components/CancelConfirmationDialog";
import { PROVIDER_NAME } from "./components/DownloadTaskCard";
import { FileBrowser } from "./components/FileBrowser";
import { GlobalDownloadControls } from "./components/GlobalDownloadControls";
import { Header } from "./components/Header";
import { ArrowDownIcon } from "./components/Icons";
import { LinkInputBar, type LinkInputBarHandle } from "./components/LinkInputBar";
import { ToastStack } from "./components/NotificationToast";
import { SettingsPanel } from "./components/SettingsPanel";
import { SignInPanel } from "./components/SignInPanel";
import { StorageSelector } from "./components/StorageSelector";
import { TaskList } from "./components/TaskList";
import { api, errorMessage, isAppError } from "./lib/api";
import { subscribe } from "./lib/events";
import { applyTheme, watchSystemTheme } from "./lib/theme";
import type { FileView, LinkAnalysis, Provider, Settings, TaskView, ThemeSetting } from "./lib/types";
import { applyProgress, removeTask, reorderTasks, upsertTask } from "./state/reducers";
import { pushToast, store, useStore } from "./state/store";

interface LinkError {
  message: string;
  code: string;
  provider?: Provider;
}

function saveSettings(patch: Partial<Settings>) {
  const next = { ...store.get().settings, ...patch };
  store.set({ settings: next });
  return api
    .updateSettings(next)
    .then((saved) => store.set({ settings: saved }))
    .catch((e) => pushToast({ kind: "error", level: "error", title: "Couldn't save settings", message: errorMessage(e) }));
}

export function App() {
  const ready = useStore((s) => s.ready);
  const tasks = useStore((s) => s.tasks);
  const settings = useStore((s) => s.settings);
  const network = useStore((s) => s.network);
  const credentials = useStore((s) => s.credentials);

  const [analysis, setAnalysis] = useState<LinkAnalysis | null>(null);
  const [analysing, setAnalysing] = useState(false);
  const [linkError, setLinkError] = useState<LinkError | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [signIn, setSignIn] = useState<{ focus: Provider | null } | null>(null);
  const accounts = useStore((s) => s.accounts);
  const [cancelTarget, setCancelTarget] = useState<CancelTarget | null>(null);
  const linkRef = useRef<LinkInputBarHandle>(null);
  const lastLink = useRef("");

  // Connect to backend events, then load the persisted state.
  useEffect(() => {
    let alive = true;
    let unsubscribe: (() => void) | null = null;
    (async () => {
      const unsub = await subscribe({
        taskUpsert: (t) => store.set((s) => ({ tasks: upsertTask(s.tasks, t) })),
        taskRemoved: (id) => store.set((s) => ({ tasks: removeTask(s.tasks, id) })),
        taskOrder: (ids) => store.set((s) => ({ tasks: reorderTasks(s.tasks, ids) })),
        progress: (p) => store.set((s) => applyProgress(s, p)),
        network: (n) => store.set({ network: n }),
        storage: (v) => store.set({ volumes: v }),
        toast: (t) => pushToast(t),
        settings: (s) => store.set({ settings: s }),
        accounts: (a) => store.set({ accounts: a }),
      });
      if (!alive) {
        unsub();
        return;
      }
      unsubscribe = unsub;
      const [snap, accounts, creds] = await Promise.all([
        api.snapshot(),
        api.listAccounts().catch(() => []),
        api.credentialStatus().catch(() => null),
      ]);
      if (!alive) return;
      store.set({
        ready: true,
        tasks: snap.tasks,
        settings: snap.settings,
        network: snap.network,
        volumes: snap.volumes,
        accounts,
        credentials: creds,
      });
    })().catch((e) =>
      pushToast({ kind: "error", level: "error", title: "Couldn't start Downloaderr", message: errorMessage(e) }),
    );
    return () => {
      alive = false;
      unsubscribe?.();
    };
  }, []);

  // Theme: explicit light/dark, or follow the OS live.
  useEffect(() => {
    if (!ready) return;
    applyTheme(settings.theme);
    if (settings.theme !== "system") return;
    return watchSystemTheme(() => applyTheme("system"));
  }, [ready, settings.theme]);

  const changeTheme = useCallback((theme: ThemeSetting) => {
    applyTheme(theme);
    void saveSettings({ theme });
  }, []);

  // ⌘V / Ctrl+V anywhere focuses the link bar so the paste lands there.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.key.toLowerCase() !== "v") return;
      const el = document.activeElement;
      const typing = el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement;
      if (!typing && !analysis && !settingsOpen && !signIn && !cancelTarget) linkRef.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [analysis, settingsOpen, signIn, cancelTarget]);

  const analyse = useCallback(async (link: string) => {
    lastLink.current = link;
    setAnalysing(true);
    setLinkError(null);
    try {
      setAnalysis(await api.analyseLink(link));
    } catch (e) {
      setLinkError({
        message: errorMessage(e),
        code: isAppError(e) ? e.code : "",
        provider: isAppError(e) ? e.provider : undefined,
      });
    } finally {
      setAnalysing(false);
    }
  }, []);

  const connectAndRetry = useCallback(
    async (provider: Provider) => {
      setAnalysing(true);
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
        setAnalysing(false);
        setLinkError({ message: errorMessage(e), code: "auth" });
        return;
      }
      await analyse(lastLink.current);
    },
    [analyse],
  );

  const configured = (p: Provider) => (p === "google" ? credentials?.google : credentials?.microsoft) !== false;
  const needsAccount =
    !!linkError && (linkError.code === "auth_required" || linkError.code === "access_denied" || linkError.code === "not_configured");
  const errorAction =
    needsAccount && linkError?.provider
      ? configured(linkError.provider) && linkError.code !== "not_configured"
        ? {
            label:
              linkError.code === "auth_required"
                ? `Sign in to ${PROVIDER_NAME[linkError.provider]}`
                : "Sign in with another account",
            onClick: () => void connectAndRetry(linkError.provider!),
          }
        : {
            label: `Set up ${PROVIDER_NAME[linkError.provider]} sign-in`,
            onClick: () => setSignIn({ focus: linkError.provider! }),
          }
      : needsAccount
        ? { label: "Sign in", onClick: () => setSignIn({ focus: null }) }
        : null;

  const visible = useMemo(
    () => (settings.showCompleted ? tasks : tasks.filter((t) => t.status !== "completed")),
    [tasks, settings.showCompleted],
  );
  const fullOrder = useMemo(() => tasks.map((t) => t.id), [tasks]);
  const downloading = tasks.filter((t) => t.status === "downloading").length;
  const waiting = tasks.filter((t) => t.status === "queued").length;

  const onCancelTask = useCallback(
    (t: TaskView) => setCancelTarget({ kind: "task", id: t.id, name: `${t.code} · ${t.name}` }),
    [],
  );
  const onCancelFile = useCallback(
    (f: FileView) => setCancelTarget({ kind: "file", id: f.id, name: f.name }),
    [],
  );
  const closeCancel = useCallback(() => setCancelTarget(null), []);
  const closeBrowser = useCallback(() => setAnalysis(null), []);
  const closeSettings = useCallback(() => setSettingsOpen(false), []);
  const closeSignIn = useCallback(() => setSignIn(null), []);

  return (
    <div className="app">
      <Header
        network={network}
        theme={settings.theme}
        onThemeChange={changeTheme}
        onOpenSettings={() => setSettingsOpen(true)}
        onOpenSignIn={() => setSignIn({ focus: null })}
        accountCount={accounts.length}
      />

      <div className="column">
        <LinkInputBar
          ref={linkRef}
          busy={analysing}
          error={linkError?.message ?? null}
          errorAction={errorAction}
          onSubmit={(link) => void analyse(link)}
          onChange={() => linkError && setLinkError(null)}
        />
      </div>

      <StorageSelector
        destination={settings.defaultDestination}
        onChange={(p) => void saveSettings({ defaultDestination: p })}
      />

      <main className="column downloads">
        <div className="downloads-head">
          <div className="downloads-title">
            Downloads<span className="count">{visible.length}</span>
          </div>
          <div className="downloads-summary">
            {downloading > 0 && `${downloading} downloading`}
            {downloading > 0 && waiting > 0 && " · "}
            {waiting > 0 && `${waiting} waiting`}
          </div>
        </div>
        <div className="downloads-scroll">
          {visible.length === 0 ? (
            <div className="empty">
              <div>
                <div className="empty-icon">
                  <ArrowDownIcon size={24} />
                </div>
                <div className="empty-title">{ready ? "No downloads yet" : "Loading…"}</div>
                <div>Paste a Google Drive or OneDrive link above to choose files.</div>
              </div>
            </div>
          ) : (
            <TaskList tasks={visible} fullOrder={fullOrder} onCancelTask={onCancelTask} onCancelFile={onCancelFile} />
          )}
        </div>
      </main>

      <GlobalDownloadControls />
      <ToastStack />

      {analysis && (
        <FileBrowser
          analysis={analysis}
          destination={settings.defaultDestination}
          onDestinationChange={(p) => void saveSettings({ defaultDestination: p })}
          onClose={closeBrowser}
          onAdded={(task) => {
            setAnalysis(null);
            linkRef.current?.clear();
            pushToast({
              kind: "added",
              level: "success",
              title: "Added to downloads",
              message: `${task.code} · ${task.name} (${task.totalFiles} ${task.totalFiles === 1 ? "file" : "files"})`,
            });
          }}
        />
      )}

      {settingsOpen && (
        <SettingsPanel
          onClose={closeSettings}
          onThemeChange={changeTheme}
          onOpenSignIn={() => {
            setSettingsOpen(false);
            setSignIn({ focus: null });
          }}
        />
      )}

      {signIn && <SignInPanel onClose={closeSignIn} focus={signIn.focus} />}

      {cancelTarget && (
        <CancelConfirmationDialog
          target={cancelTarget}
          onKeep={closeCancel}
          onConfirm={async () => {
            try {
              if (cancelTarget.kind === "task") await api.cancelTask(cancelTarget.id);
              else await api.cancelFile(cancelTarget.id);
            } catch (e) {
              pushToast({ kind: "error", level: "error", title: "Couldn't cancel", message: errorMessage(e) });
            } finally {
              setCancelTarget(null);
            }
          }}
        />
      )}
    </div>
  );
}
