import type { Toast } from "../lib/types";
import { dismissToast, useStore } from "../state/store";
import { AlertIcon, CheckCircleIcon, CloseIcon, InfoIcon } from "./Icons";

function ToastIcon({ level }: { level: Toast["level"] }) {
  if (level === "success") return <CheckCircleIcon size={18} />;
  if (level === "error" || level === "warning") return <AlertIcon size={18} />;
  return <InfoIcon size={18} />;
}

export function NotificationToast({ toast }: { toast: Toast }) {
  return (
    <div className={`toast ${toast.level}`} role={toast.level === "error" ? "alert" : "status"}>
      <span className="toast-icon">
        <ToastIcon level={toast.level} />
      </span>
      <div style={{ minWidth: 0 }}>
        <div className="toast-title">{toast.title}</div>
        {toast.message && <div className="toast-message">{toast.message}</div>}
      </div>
      <button type="button" className="icon-button small" aria-label="Dismiss" onClick={() => dismissToast(toast.id)}>
        <CloseIcon size={14} />
      </button>
    </div>
  );
}

export function ToastStack() {
  const toasts = useStore((s) => s.toasts);
  return (
    <div className="toasts" aria-live="polite">
      {toasts.map((t) => (
        <NotificationToast key={t.id} toast={t} />
      ))}
    </div>
  );
}
