// Typed subscriptions to backend events (src-tauri/src/events.rs).

import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type {
  Account,
  NetworkState,
  ProgressEvent,
  Settings,
  TaskView,
  ToastPayload,
  VolumeInfo,
} from "./types";

export interface EventHandlers {
  taskUpsert: (task: TaskView) => void;
  taskRemoved: (taskId: number) => void;
  taskOrder: (ids: number[]) => void;
  progress: (p: ProgressEvent) => void;
  network: (n: NetworkState) => void;
  storage: (v: VolumeInfo[]) => void;
  toast: (t: ToastPayload) => void;
  settings: (s: Settings) => void;
  accounts: (a: Account[]) => void;
}

export async function subscribe(h: EventHandlers): Promise<() => void> {
  const unlisten: UnlistenFn[] = await Promise.all([
    listen<TaskView>("task-upsert", (e) => h.taskUpsert(e.payload)),
    listen<number>("task-removed", (e) => h.taskRemoved(e.payload)),
    listen<number[]>("task-order", (e) => h.taskOrder(e.payload)),
    listen<ProgressEvent>("progress", (e) => h.progress(e.payload)),
    listen<NetworkState>("network", (e) => h.network(e.payload)),
    listen<VolumeInfo[]>("storage", (e) => h.storage(e.payload)),
    listen<ToastPayload>("toast", (e) => h.toast(e.payload)),
    listen<Settings>("settings", (e) => h.settings(e.payload)),
    listen<Account[]>("accounts", (e) => h.accounts(e.payload)),
  ]);
  return () => unlisten.forEach((u) => u());
}
