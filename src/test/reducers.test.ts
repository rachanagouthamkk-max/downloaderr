import { describe, expect, it } from "vitest";

import type { FileView, TaskView } from "../lib/types";
import {
  dropIndex,
  fileNumbers,
  mergeProgress,
  moveTask,
  removeTask,
  reorderTasks,
  targetIndexInFull,
  taskNumbers,
  upsertTask,
} from "../state/reducers";

function task(id: number, extra: Partial<TaskView> = {}): TaskView {
  return {
    id,
    code: `G${id}`,
    name: `Task ${id}`,
    provider: "google",
    status: "queued",
    error: null,
    destination: "/tmp",
    volumeLabel: "SSD",
    createdAt: 0,
    completedAt: null,
    totalBytes: 100,
    downloadedBytes: 0,
    sizeKnown: true,
    totalFiles: 1,
    completedFiles: 0,
    activeFiles: 0,
    failedFiles: 0,
    files: [],
    ...extra,
  };
}

function file(extra: Partial<FileView> = {}): FileView {
  return {
    id: 1,
    taskId: 1,
    name: "Clip_001.MOV",
    remotePath: "Shoot",
    localPath: "/tmp/Shoot/Clip_001.MOV",
    mimeType: "video/quicktime",
    size: 4_000,
    downloaded: 1_000,
    status: "queued",
    error: null,
    attempts: 0,
    retryInMs: null,
    thumbnail: null,
    ...extra,
  };
}

const ids = (ts: TaskView[]) => ts.map((t) => t.id);

describe("task list reducers", () => {
  it("upserts and removes", () => {
    let ts = [task(1), task(2)];
    ts = upsertTask(ts, task(2, { name: "Renamed" }));
    expect(ts[1].name).toBe("Renamed");
    ts = upsertTask(ts, task(3));
    expect(ids(ts)).toEqual([1, 2, 3]);
    expect(ids(removeTask(ts, 2))).toEqual([1, 3]);
  });

  it("reorders to match the backend order", () => {
    const ts = [task(1), task(2), task(3)];
    expect(ids(reorderTasks(ts, [3, 1, 2]))).toEqual([3, 1, 2]);
    expect(ids(reorderTasks(ts, [2]))).toEqual([2, 1, 3]);
  });

  it("moves a task to an index after removal", () => {
    const ts = [task(1), task(2), task(3)];
    expect(ids(moveTask(ts, 2, 0))).toEqual([2, 1, 3]);
    expect(ids(moveTask(ts, 1, 2))).toEqual([2, 3, 1]);
  });

  it("converts drop slots", () => {
    expect(dropIndex(0, 2)).toBe(1);
    expect(dropIndex(2, 0)).toBe(0);
  });

  it("maps visible drop positions to the full queue when completed tasks are hidden", () => {
    // Full queue: 1 (completed, hidden), 2, 3, 4. Drag 4 to the top of the visible list.
    expect(targetIndexInFull([1, 2, 3, 4], 4, [2, 3], 0)).toBe(1);
    // Drag 2 below 3.
    expect(targetIndexInFull([1, 2, 3, 4], 2, [3, 4], 1)).toBe(2);
    // Drag 2 to the end.
    expect(targetIndexInFull([1, 2, 3, 4], 2, [3, 4], 2)).toBe(3);
  });

  it("merges progress without touching other entries", () => {
    const a = { id: 1, v: 1 };
    const b = { id: 2, v: 1 };
    const merged = mergeProgress({ 1: a, 2: b }, [{ id: 2, v: 5 }]);
    expect(merged[1]).toBe(a);
    expect(merged[2].v).toBe(5);
  });
});

describe("live numbers", () => {
  it("uses progress events only while a file is active", () => {
    const p = { id: 1, taskId: 1, downloaded: 2_400, total: 4_000, speed: 8_200, eta: 195, verifying: false };
    expect(fileNumbers(file({ status: "downloading" }), p).downloaded).toBe(2_400);
    expect(fileNumbers(file({ status: "paused_manual" }), p).downloaded).toBe(1_000);
    expect(fileNumbers(file({ status: "completed" }), p).downloaded).toBe(4_000);
    expect(fileNumbers(file({ status: "paused_manual" }), p).speed).toBe(0);
  });

  it("computes task progress from bytes", () => {
    const t = task(1, { status: "downloading", totalBytes: 50, downloadedBytes: 10 });
    const p = { id: 1, downloaded: 32, total: 50, sizeKnown: true, speed: 1, eta: 18, activeFiles: 3, completedFiles: 15 };
    const n = taskNumbers(t, p);
    expect(n.downloaded).toBe(32);
    expect(n.activeFiles).toBe(3);
    expect(taskNumbers({ ...t, status: "paused_manual" }, p).downloaded).toBe(10);
  });
});
