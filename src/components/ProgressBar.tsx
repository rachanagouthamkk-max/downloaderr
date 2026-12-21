// Progress bar from reference image 1: thin pill track, bold percentage
// pinned above the right end (it never travels with the fill). The fill is
// driven only by real downloaded bytes reported by the download engine.

import { memo } from "react";

export interface ProgressBarProps {
  downloadedBytes: number;
  totalBytes: number | null;
  compact?: boolean;
  /** Transferring right now. Unknown sizes only animate while active. */
  active?: boolean;
  paused?: boolean;
  /** Optional accessible label, e.g. the file name. */
  label?: string;
}

function ProgressBarInner({
  downloadedBytes,
  totalBytes,
  compact = false,
  active = true,
  paused = false,
  label = "Download progress",
}: ProgressBarProps) {
  const hasTotal = totalBytes !== null && totalBytes > 0;
  const percentage = hasTotal
    ? Math.min(100, Math.max(0, (downloadedBytes / totalBytes!) * 100))
    : 0;
  const displayPercentage = Math.floor(percentage);
  const indeterminate = !hasTotal && active;

  const classes = ["download-progress"];
  if (compact) classes.push("compact");
  if (paused) classes.push("paused");

  return (
    <div className={classes.join(" ")}>
      <div className={hasTotal || indeterminate ? "progress-heading" : "progress-heading muted"} aria-hidden="true">
        {hasTotal ? `${displayPercentage}%` : indeterminate ? "Downloading…" : "—"}
      </div>
      <div
        className="progress-track"
        role="progressbar"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={hasTotal ? displayPercentage : undefined}
        aria-valuetext={hasTotal ? `${displayPercentage}%` : indeterminate ? "Downloading, size unknown" : undefined}
      >
        <div
          className={indeterminate ? "progress-fill indeterminate" : "progress-fill"}
          style={{ width: hasTotal ? `${percentage}%` : indeterminate ? undefined : "0%" }}
        />
      </div>
    </div>
  );
}

export const ProgressBar = memo(ProgressBarInner);
