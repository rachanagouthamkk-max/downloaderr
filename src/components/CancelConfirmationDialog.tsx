// Confirmation before cancelling. Cancelling deletes the item's partial local
// data; the original cloud file is never touched.

import { useEffect, useRef, useState } from "react";

export interface CancelTarget {
  kind: "file" | "task";
  id: number;
  name: string;
}

interface Props {
  target: CancelTarget;
  onKeep: () => void;
  onConfirm: () => Promise<void>;
}

export function CancelConfirmationDialog({ target, onKeep, onConfirm }: Props) {
  const keepRef = useRef<HTMLButtonElement>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    keepRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) onKeep();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onKeep]);

  const isTask = target.kind === "task";
  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && !busy && onKeep()}>
      <div className="dialog" role="alertdialog" aria-modal="true" aria-labelledby="cancel-title" aria-describedby="cancel-desc">
        <h3 id="cancel-title">{isTask ? "Cancel task?" : "Cancel download?"}</h3>
        <div id="cancel-desc">
          {isTask ? (
            <>
              <p>All incomplete local downloads belonging to this task will be deleted.</p>
              <p>Completed files and original cloud files will not be affected.</p>
            </>
          ) : (
            <>
              <p>The partially downloaded local file will be deleted.</p>
              <p>The original cloud file will not be affected.</p>
            </>
          )}
          <p style={{ marginTop: 10, color: "var(--text-primary)", fontWeight: 500 }}>{target.name}</p>
        </div>
        <div className="dialog-actions">
          <button ref={keepRef} type="button" className="pill-button large" onClick={onKeep} disabled={busy}>
            Keep downloading
          </button>
          <button
            type="button"
            className="pill-button large destructive"
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              try {
                await onConfirm();
              } finally {
                setBusy(false);
              }
            }}
          >
            {busy && <span className="spinner small" />}
            {isTask ? "Cancel task" : "Cancel download"}
          </button>
        </div>
      </div>
    </div>
  );
}
