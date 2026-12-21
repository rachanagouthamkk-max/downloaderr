// Bottom bar: only "Pause all" and "Resume all". There is deliberately no
// "Cancel all": cancelling is per task or per file only.

import { useState } from "react";

import { api, errorMessage } from "../lib/api";
import { formatSpeed, plural } from "../lib/format";
import { isTaskFinished } from "../state/reducers";
import { pushToast, useStore } from "../state/store";
import { PauseIcon, PlayIcon } from "./Icons";

export function GlobalDownloadControls() {
  const tasks = useStore((s) => s.tasks);
  const taskProgress = useStore((s) => s.taskProgress);
  const globalPaused = useStore((s) => s.settings.globalPaused);
  const [busy, setBusy] = useState(false);

  const downloading = tasks.filter((t) => t.status === "downloading");
  const waiting = tasks.filter((t) => t.status === "queued" || t.status === "paused_priority").length;
  const pausable = tasks.some((t) => !isTaskFinished(t.status) && t.status !== "failed" && t.status !== "paused_manual");
  const resumable = globalPaused || tasks.some((t) => t.status === "paused_manual");
  const speed = downloading.reduce((sum, t) => sum + (taskProgress[t.id]?.speed ?? 0), 0);

  const run = (p: () => Promise<void>) => {
    setBusy(true);
    p()
      .catch((e) => pushToast({ kind: "error", level: "error", title: "Action failed", message: errorMessage(e) }))
      .finally(() => setBusy(false));
  };

  return (
    <footer className="global-bar">
      <div className="column global-bar-inner">
        <div className="global-summary" aria-live="polite">
          {globalPaused ? (
            <span>
              <strong>All downloads paused</strong>
            </span>
          ) : downloading.length > 0 ? (
            <>
              <span>
                <strong>{plural(downloading.length, "task")}</strong> downloading
              </span>
              <span>↓ {formatSpeed(speed)}</span>
            </>
          ) : (
            <span>Nothing downloading</span>
          )}
          {waiting > 0 && <span>{waiting} waiting</span>}
        </div>
        <div className="global-buttons">
          <button type="button" className="pill-button" disabled={busy || !pausable} onClick={() => run(api.pauseAll)}>
            <PauseIcon size={16} /> Pause all
          </button>
          <button type="button" className="pill-button" disabled={busy || !resumable} onClick={() => run(api.resumeAll)}>
            <PlayIcon size={16} /> Resume all
          </button>
        </div>
      </div>
    </footer>
  );
}
