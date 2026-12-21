// Pure state transitions, kept separate so they can be unit-tested.

import type { FileProgress, FileStatus, FileView, ProgressEvent, TaskProgress, TaskStatus, TaskView } from "../lib/types";

export function upsertTask(tasks: TaskView[], view: TaskView): TaskView[] {
  const i = tasks.findIndex((t) => t.id === view.id);
  if (i === -1) return [...tasks, view];
  const next = tasks.slice();
  next[i] = view;
  return next;
}

export function removeTask(tasks: TaskView[], id: number): TaskView[] {
  return tasks.filter((t) => t.id !== id);
}

/** Reorders tasks to match `ids`; unknown tasks keep their relative order at the end. */
export function reorderTasks(tasks: TaskView[], ids: number[]): TaskView[] {
  const byId = new Map(tasks.map((t) => [t.id, t]));
  const ordered: TaskView[] = [];
  for (const id of ids) {
    const t = byId.get(id);
    if (t) {
      ordered.push(t);
      byId.delete(id);
    }
  }
  return [...ordered, ...tasks.filter((t) => byId.has(t.id))];
}

/** Moves one task to `toIndex` (index in the list after removal). */
export function moveTask(tasks: TaskView[], id: number, toIndex: number): TaskView[] {
  const from = tasks.findIndex((t) => t.id === id);
  if (from === -1) return tasks;
  const next = tasks.slice();
  const [item] = next.splice(from, 1);
  next.splice(Math.max(0, Math.min(toIndex, next.length)), 0, item);
  return next;
}

/** Index in the post-removal list for a drop before visual slot `slot`. */
export function dropIndex(from: number, slot: number): number {
  return slot > from ? slot - 1 : slot;
}

export function mergeProgress<T extends { id: number }>(current: Record<number, T>, updates: T[]): Record<number, T> {
  if (updates.length === 0) return current;
  const next = { ...current };
  for (const u of updates) next[u.id] = u;
  return next;
}

export function applyProgress(
  state: { fileProgress: Record<number, FileProgress>; taskProgress: Record<number, TaskProgress> },
  p: ProgressEvent,
) {
  return {
    fileProgress: mergeProgress(state.fileProgress, p.files),
    taskProgress: mergeProgress(state.taskProgress, p.tasks),
  };
}

export const ACTIVE_FILE: FileStatus[] = ["downloading", "verifying"];

export function isFileActive(f: FileView): boolean {
  return ACTIVE_FILE.includes(f.status);
}

export function isTaskFinished(s: TaskStatus): boolean {
  return s === "completed" || s === "cancelled";
}

export function isTaskPaused(s: TaskStatus): boolean {
  return s.startsWith("paused_");
}

export const TASK_STATUS_LABEL: Record<TaskStatus, string> = {
  downloading: "Downloading",
  queued: "Waiting in queue",
  paused_manual: "Paused manually",
  paused_priority: "Paused by priority",
  paused_network: "Paused — network unavailable",
  paused_storage: "Paused — insufficient storage",
  paused_drive: "Paused — drive disconnected",
  completed: "Completed",
  failed: "Failed",
  cancelled: "Cancelled",
};

export const FILE_STATUS_LABEL: Record<FileStatus, string> = {
  queued: "Waiting",
  downloading: "Downloading",
  verifying: "Verifying",
  paused_manual: "Paused",
  needs_permission: "Needs your permission",
  completed: "Completed",
  failed: "Failed",
  cancelled: "Cancelled",
  skipped: "Skipped — already exists",
};

/** Live numbers for a file: progress events while active, otherwise the view. */
export function fileNumbers(f: FileView, p: FileProgress | undefined) {
  const active = isFileActive(f);
  const downloaded = active && p ? p.downloaded : f.status === "completed" ? (f.size ?? f.downloaded) : f.downloaded;
  const total = f.size ?? (active && p ? p.total : null);
  return {
    downloaded,
    total,
    speed: active && p ? p.speed : 0,
    eta: active && p ? p.eta : null,
    verifying: active && !!p?.verifying,
  };
}

/** Live numbers for a task, computed from bytes (never averaged per file). */
export function taskNumbers(t: TaskView, p: TaskProgress | undefined) {
  const live = t.status === "downloading" && p;
  return {
    downloaded: live ? p.downloaded : t.downloadedBytes,
    total: t.totalBytes,
    sizeKnown: t.sizeKnown,
    speed: live ? p.speed : 0,
    eta: live ? p.eta : null,
    activeFiles: live ? p.activeFiles : t.activeFiles,
    completedFiles: live ? p.completedFiles : t.completedFiles,
  };
}

/**
 * Converts a drop position in the *visible* list (which may hide completed
 * tasks) into an index for the full queue, as expected by `move_task`.
 *
 * `visibleOthers` are the visible task ids without the dragged task, and
 * `slot` is where the dragged task should land among them.
 */
export function targetIndexInFull(fullOrder: number[], draggedId: number, visibleOthers: number[], slot: number): number {
  const fullOthers = fullOrder.filter((id) => id !== draggedId);
  if (visibleOthers.length === 0) return fullOthers.length;
  if (slot < visibleOthers.length) {
    const i = fullOthers.indexOf(visibleOthers[slot]);
    return i === -1 ? fullOthers.length : i;
  }
  const last = fullOthers.indexOf(visibleOthers[visibleOthers.length - 1]);
  return last === -1 ? fullOthers.length : last + 1;
}
