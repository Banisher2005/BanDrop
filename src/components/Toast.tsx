import { CheckIcon, XIcon } from "./Icons";

export interface ToastMessage {
  id: number;
  text: string;
}

interface ToastProps {
  toast: ToastMessage | null;
  hasDockedBar: boolean;
  onDismiss: () => void;
}

export function Toast({ toast, hasDockedBar, onDismiss }: ToastProps) {
  if (!toast) return null;

  return (
    <div
      className={`toast ${hasDockedBar ? "above-dock" : ""}`}
      role="status"
      aria-live="polite"
    >
      <span className="toast-icon">
        <CheckIcon size={15} />
      </span>
      <span className="toast-text">{toast.text}</span>
      <button
        type="button"
        className="toast-close"
        onClick={onDismiss}
        aria-label="Dismiss notification"
      >
        <XIcon size={14} />
      </button>
    </div>
  );
}
