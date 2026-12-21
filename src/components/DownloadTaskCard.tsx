// A download task: collapsible card with overall progress (from bytes),
// statistics, hover-only actions and the list of its files.

import { memo, useEffect, useRef, useState, type KeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";

import { api, errorMessage } from "../lib/api";
import { formatBytes, formatEta, formatSpeed, middleTruncate, plural } from "../lib/format";
import type { FileView, TaskView } from "../lib/types";
import { TASK_STATUS_LABEL, isTaskFinished, isTaskPaused, taskNumbers } from "../state/reducers";
import { pushToast, useStore } from "../state/store";
import { DownloadFileRow } from "./DownloadFileRow";
import {
  CancelIcon,
  ChevronDownIcon,
  GripIcon,
  PauseIcon,
  PencilIcon,
  PlayIcon,
  RemoveIcon,
  RetryIcon,
  RevealIcon,
} from "./Icons";
import { ProgressBar } from "./ProgressBar";

export const PROVIDER_NAME = { google: "Google Drive", onedrive: "OneDrive" } as const;

export function ProviderBadge({ provider }: { provider: TaskView["provider"] }) {
  return (
    <span className="provider-badge" aria-label={PROVIDER_NAME[provider]} title={PROVIDER_NAME[provider]}>
      {provider === "google" ? "G" : "O"}
    </span>
  );
}

interface Props {
  task: TaskView;
  dragging: boolean;
  dragOffset: number;
  onDragStart: (taskId: number, e: ReactPointerEvent<HTMLButtonElement>) => void;
  onDragMove: (e: ReactPointerEvent<HTMLButtonElement>) => void;
  onDragEnd: () => void;
  onMove: (taskId: number, delta: -1 | 1) => void;
  onCancelTask: (task: TaskView) => void;
  onCancelFile: (file: FileView) => void;
}

function act(p: Promise<unknown>) {
  p.catch((e) => pushToast({ kind: "error", level: "error", title: "Action failed", message: errorMessage(e) }));
}

function DownloadTaskCardInner({
  task,
  dragging,
  dragOffset,
  onDragStart,
  onDragMove,
  onDragEnd,
  onMove,
  onCancelTask,
  onCancelFile,
}: Props) {
  const progress = useStore((s) => s.taskProgress[task.id]);
  const [expanded, setExpanded] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [draft, setDraft] = useState(task.name);
  const renameRef = useRef<HTMLInputElement>(null);
  const renameDone = useRef(false);

  useEffect(() => {
    if (renaming) {
      renameRef.current?.focus();
      renameRef.current?.select();
    }
  }, [renaming]);

  const n = taskNumbers(task, progress);
  const status = task.status;
  const active = status === "downloading";
  const finished = isTaskFinished(status);
  const paused = isTaskPaused(status);
  const alert = status === "failed" || status === "paused_storage" || status === "paused_drive" || status === "paused_network";
  const remaining = Math.max(0, n.total - n.downloaded);

  const canPause = active || status === "queued" || (paused && status !== "paused_manual");
  const canResume = status === "paused_manual" || status === "failed";
  const canCancel = !finished;

  const startRename = () => {
    renameDone.current = false;
    setDraft(task.name);
    setRenaming(true);
  };

  const cancelRename = () => {
    renameDone.current = true;
    setDraft(task.name);
    setRenaming(false);
  };

  const commitRename = () => {
    // Enter and the blur that follows must not rename twice.
    if (renameDone.current) return;
    renameDone.current = true;
    const name = draft.trim();
    setRenaming(false);
    if (name && name !== task.name) act(api.renameTask(task.id, name));
    else setDraft(task.name);
  };

  const onHandleKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key === "ArrowUp") {
      e.preventDefault();
      onMove(task.id, -1);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      onMove(task.id, 1);
    }
  };

  const toggle = () => setExpanded((x) => !x);

  return (
    <article
      className={["task", dragging ? "dragging" : "", finished ? "finished" : ""].join(" ").trim()}
      style={dragging ? { transform: `translateY(${dragOffset}px) scale(1.01)` } : undefined}
      aria-label={`${task.code} ${task.name}`}
    >
      <div
        className="task-head"
        onClick={(e) => {
          if ((e.target as HTMLElement).closest("button, input")) return;
          toggle();
        }}
      >
        <button
          type="button"
          className="drag-handle"
          aria-label={`Reorder ${task.code}. Drag, or use the up and down arrow keys.`}
          data-tip="Drag to reorder"
          onPointerDown={(e) => onDragStart(task.id, e)}
          onPointerMove={onDragMove}
          onPointerUp={onDragEnd}
          onPointerCancel={onDragEnd}
          onKeyDown={onHandleKey}
        >
          <GripIcon size={18} />
        </button>

        <div className="task-title">
          <div className="task-name-row">
            <span className="task-code">{task.code}</span>
            <span className="task-code" aria-hidden="true">
              ·
            </span>
            {renaming ? (
              <input
                ref={renameRef}
                className="rename-input"
                value={draft}
                maxLength={120}
                aria-label="Task name"
                onChange={(e) => setDraft(e.target.value)}
                onBlur={commitRename}
                onKeyDown={(e) => {
                  if (e.key === "Enter") commitRename();
                  if (e.key === "Escape") cancelRename();
                }}
              />
            ) : (
              <span className="task-name" title={task.name}>
                {task.name}
              </span>
            )}
          </div>
          <div className="task-sub">
            <ProviderBadge provider={task.provider} />
            <span>
              {PROVIDER_NAME[task.provider]} · {plural(task.totalFiles, "file")}
            </span>
            <span className={active ? "status-chip active" : alert ? "status-chip alert" : "status-chip"}>
              {TASK_STATUS_LABEL[status]}
            </span>
          </div>
        </div>

        <div className="hover-actions">
          {canPause && (
            <button
              type="button"
              className="icon-button small"
              aria-label={`Pause ${task.code}`}
              data-tip="Pause task"
              onClick={() => act(api.pauseTask(task.id))}
            >
              <PauseIcon size={16} />
            </button>
          )}
          {canResume && (
            <button
              type="button"
              className="icon-button small"
              aria-label={status === "failed" ? `Retry failed files in ${task.code}` : `Resume ${task.code}`}
              data-tip={status === "failed" ? "Retry failed files" : "Resume task"}
              onClick={() => act(api.resumeTask(task.id))}
            >
              {status === "failed" ? <RetryIcon size={16} /> : <PlayIcon size={16} />}
            </button>
          )}
          <button
            type="button"
            className="icon-button small"
            aria-label={`Rename ${task.code}`}
            data-tip="Rename task"
            onClick={startRename}
          >
            <PencilIcon size={16} />
          </button>
          <button
            type="button"
            className="icon-button small"
            aria-label={`Show ${task.code} in folder`}
            data-tip="Show in folder"
            onClick={() => act(api.reveal(task.id))}
          >
            <RevealIcon size={16} />
          </button>
          {canCancel ? (
            <button
              type="button"
              className="icon-button small danger"
              aria-label={`Cancel ${task.code}`}
              data-tip="Cancel task"
              onClick={() => onCancelTask(task)}
            >
              <CancelIcon size={16} />
            </button>
          ) : (
            <button
              type="button"
              className="icon-button small"
              aria-label={`Remove ${task.code} from the list`}
              data-tip="Remove from list (files stay)"
              onClick={() => act(api.removeTask(task.id))}
            >
              <RemoveIcon size={16} />
            </button>
          )}
        </div>

        <button
          type="button"
          className="icon-button small"
          aria-label={expanded ? "Collapse task" : "Expand task"}
          aria-expanded={expanded}
          onClick={toggle}
        >
          <ChevronDownIcon size={18} className={expanded ? "chevron open" : "chevron"} />
        </button>
      </div>

      <div className="task-body">
        <ProgressBar
          downloadedBytes={n.downloaded}
          totalBytes={n.sizeKnown ? n.total : null}
          active={active}
          paused={paused}
          label={`${task.code} progress`}
        />
        <div className="stats-row">
          <span>
            <span className="primary">
              {formatBytes(n.downloaded)} / {n.sizeKnown ? formatBytes(n.total) : `${formatBytes(n.total)}+`}
            </span>
            {!finished && <> · {formatBytes(remaining)} left</>}
          </span>
          {active && (
            <span>
              ↓ {formatSpeed(n.speed)} · {formatEta(n.eta)}
            </span>
          )}
        </div>
        <div className="meta-row">
          {n.completedFiles} of {plural(task.totalFiles, "file")} completed
          {n.activeFiles > 0 && <> · {n.activeFiles} active</>}
          {task.failedFiles > 0 && <> · {task.failedFiles} failed</>}
        </div>
        {task.error && <div className="task-error">{task.error}</div>}

        {expanded && (
          <div className="task-details">
            <div className="dest-line">
              <span title={task.destination}>
                → {task.volumeLabel ? `${task.volumeLabel} · ` : ""}
                {middleTruncate(task.destination, 72)}
              </span>
              <button type="button" className="link-button" onClick={() => act(api.reveal(task.id))}>
                Open folder
              </button>
            </div>
            {task.files.map((f) => (
              <DownloadFileRow key={f.id} file={f} taskStatus={status} onCancel={onCancelFile} />
            ))}
          </div>
        )}
      </div>
    </article>
  );
}

export const DownloadTaskCard = memo(DownloadTaskCardInner);
