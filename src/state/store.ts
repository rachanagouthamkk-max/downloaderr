// A tiny external store with selector hooks (no extra dependencies).

import { useSyncExternalStore } from "react";

import type {
  Account,
  CredentialStatus,
  FileProgress,
  NetworkState,
  Settings,
  TaskProgress,
  TaskView,
  Toast,
  ToastPayload,
  VolumeInfo,
} from "../lib/types";

export interface AppState {
  ready: boolean;
  tasks: TaskView[];
  settings: Settings;
  network: NetworkState;
  volumes: VolumeInfo[];
  accounts: Account[];
  credentials: CredentialStatus | null;
  fileProgress: Record<number, FileProgress>;
  taskProgress: Record<number, TaskProgress>;
  toasts: Toast[];
}

export const DEFAULT_SETTINGS: Settings = {
  theme: "system",
  defaultDestination: null,
  mode: "sequential",
  maxTasks: 2,
  maxFilesPerTask: 3,
  maxTotalFiles: 4,
  speedLimitKib: 0,
  retryAttempts: 5,
  autoResume: true,
  notifications: true,
  reserveMib: 2048,
  restoreQueue: true,
  showCompleted: true,
  globalPaused: false,
};

const initial: AppState = {
  ready: false,
  tasks: [],
  settings: DEFAULT_SETTINGS,
  network: { online: true, google: true, onedrive: true, checked: false },
  volumes: [],
  accounts: [],
  credentials: null,
  fileProgress: {},
  taskProgress: {},
  toasts: [],
};

type Listener = () => void;

let state: AppState = initial;
const listeners = new Set<Listener>();

export const store = {
  get(): AppState {
    return state;
  },
  set(update: Partial<AppState> | ((s: AppState) => Partial<AppState>)): void {
    const patch = typeof update === "function" ? update(state) : update;
    state = { ...state, ...patch };
    listeners.forEach((l) => l());
  },
  subscribe(listener: Listener): () => void {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },
  reset(): void {
    state = initial;
    listeners.forEach((l) => l());
  },
};

export function useStore<T>(selector: (s: AppState) => T): T {
  return useSyncExternalStore(store.subscribe, () => selector(store.get()));
}

let toastId = 1;

export function pushToast(t: ToastPayload): void {
  const toast: Toast = { ...t, id: toastId++ };
  store.set((s) => ({ toasts: [...s.toasts.slice(-4), toast] }));
  const ttl = t.level === "error" || t.level === "warning" ? 9000 : 5000;
  setTimeout(() => dismissToast(toast.id), ttl);
}

export function dismissToast(id: number): void {
  store.set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
}
