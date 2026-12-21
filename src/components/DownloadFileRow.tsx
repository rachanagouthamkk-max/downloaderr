// One file/clip inside a task, with its own progress bar and hover actions.

import { memo, useState } from "react";

import { api, errorMessage } from "../lib/api";
import { fileKind } from "../lib/fileKind";
import { formatBytes, formatEta, formatSpeed } from "../lib/format";
import type { FileView, TaskStatus } from "../lib/types";
import { FILE_STATUS_LABEL, fileNumbers, isTaskPaused } from "../state/reducers";
import { pushToast, useStore } from "../state/store";
import {
  ArchiveIcon,
  AudioIcon,
  CancelIcon,
  FileIcon,
  ImageIcon,
  PauseIcon,
  PlayIcon,
  RetryIcon,
  RevealIcon,
  VideoIcon,
} from "./Icons";
import { ProgressBar } from "./ProgressBar";

export function KindIcon({ name, mime, size = 18 }: { name: string; mime: string | null; size?: number }) {
  switch (fileKind(name, mime)) {
    case "video":
      return <VideoIcon size={size} />;
    case "image":
      return <ImageIcon size={size} />;
    case "audio":
      return <AudioIcon size={size} />;
    case "archive":
      return <ArchiveIcon size={size} />;
    default:
      return <FileIcon size={size} />;
  }
}

export function Thumb({ name, mime, src }: { name: string; mime: string | null; src: string | null }) {
  const [broken, setBroken] = useState(false);
  return (
    <div className="file-icon">
      {src && !broken ? (
        <img src={src} alt="" referrerPolicy="no-referrer" loading="lazy" onError={() => setBroken(true)} />
      ) : (
        <KindIcon name={name} mime={mime} />
      )}
    </div>
  );
}

interface Props {
  file: FileView;
  taskStatus: TaskStatus;
  onCancel: (file: FileView) => void;
}

function act(p: Promise<unknown>) {
  p.catch((e) => pushToast({ kind: "error", level: "error", title: "Action failed", message: errorMessage(e) }));
}

function DownloadFileRowInner({ file, taskStatus, onCancel }: Props) {
  const progress = useStore((s) => s.fileProgress[file.id]);
  const n = fileNumbers(file, progress);
  const active = file.status === "downloading" || file.status === "verifying";
  const taskPaused = isTaskPaused(taskStatus);
  const remaining = n.total !== null ? Math.max(0, n.total - n.downloaded) : null;

  let statusText: string = FILE_STATUS_LABEL[file.status];
  if (file.status === "queued" && taskPaused && taskStatus !== "paused_priority") statusText = "Paused";
  if (file.status === "queued" && file.retryInMs) statusText = "Retrying soon";
  if (n.verifying) statusText = "Verifying checksum…";

  const canPause = file.status === "queued" || active;
  const canResume = file.status === "paused_manual";
  const canCancel = !["completed", "cancelled", "skipped"].includes(file.status);
  const alert = file.status === "failed" || file.status === "needs_permission";
  const finished = file.status === "completed";
  const muted = file.status === "cancelled" || file.status === "skipped";

  return (
    <div className="file-row" style={muted ? { opacity: 0.55 } : undefined}>
      <Thumb name={file.name} mime={file.mimeType} src={file.thumbnail} />
      <div style={{ minWidth: 0 }}>
        <div className="file-top">
          <span className="file-name" title={file.localPath}>
            {file.name}
          </span>
        </div>
        <ProgressBar
          compact
          downloadedBytes={n.downloaded}
          totalBytes={n.total}
          active={active}
          paused={!active && !finished}
          label={`${file.name} progress`}
        />
        <div className="stats-row">
          <span>
            <span className="primary">
              {formatBytes(n.downloaded)} / {n.total !== null ? formatBytes(n.total) : "Unknown size"}
            </span>
            {remaining !== null && !finished && !muted && <> · {formatBytes(remaining)} left</>}
          </span>
          <span>
            {active && !n.verifying ? (
              <>
                ↓ {formatSpeed(n.speed)} · {formatEta(n.eta, true)}
              </>
            ) : (
              statusText
            )}
          </span>
        </div>
        {(file.error || file.status === "needs_permission") && (
          <div className={alert ? "file-message alert" : "file-message"}>
            <span>{file.error}</span>
            {file.status === "needs_permission" && (
              <button type="button" className="pill-button" onClick={() => act(api.approveRestart(file.id))}>
                <RetryIcon size={15} /> Restart from beginning
              </button>
            )}
          </div>
        )}
      </div>
      <div className="hover-actions file-actions">
        {canPause && (
          <button
            type="button"
            className="icon-button small"
            aria-label={`Pause ${file.name}`}
            data-tip="Pause file"
            onClick={() => act(api.pauseFile(file.id))}
          >
            <PauseIcon size={16} />
          </button>
        )}
        {canResume && (
          <button
            type="button"
            className="icon-button small"
            aria-label={`Resume ${file.name}`}
            data-tip="Resume file"
            onClick={() => act(api.resumeFile(file.id))}
          >
            <PlayIcon size={16} />
          </button>
        )}
        {file.status === "failed" && (
          <button
            type="button"
            className="icon-button small"
            aria-label={`Retry ${file.name}`}
            data-tip="Retry file"
            onClick={() => act(api.retryFile(file.id))}
          >
            <RetryIcon size={16} />
          </button>
        )}
        {finished && (
          <button
            type="button"
            className="icon-button small"
            aria-label={`Show ${file.name} in folder`}
            data-tip="Show in folder"
            onClick={() => act(api.reveal(file.taskId, file.id))}
          >
            <RevealIcon size={16} />
          </button>
        )}
        {canCancel && (
          <button
            type="button"
            className="icon-button small danger"
            aria-label={`Cancel ${file.name}`}
            data-tip="Cancel file"
            onClick={() => onCancel(file)}
          >
            <CancelIcon size={16} />
          </button>
        )}
      </div>
    </div>
  );
}

export const DownloadFileRow = memo(DownloadFileRowInner);
