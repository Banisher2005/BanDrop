import type { TransferRecord } from "../types/ipc";
import { formatBytes, formatSpeed, formatTimestamp } from "../utils/format";

interface TransfersPageProps {
  transfers: TransferRecord[];
  onRespondWifi: (id: string, accept: boolean) => void;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onCancel: (id: string) => void;
  onClearHistory: () => void;
}

const STATUS_LABELS: Record<TransferRecord["status"], string> = {
  pendingApproval: "Pending Approval",
  queued: "Queued",
  active: "Streaming",
  paused: "Paused",
  completed: "Completed",
  cancelled: "Cancelled",
  failed: "Failed",
};

export function TransfersPage({
  transfers,
  onRespondWifi,
  onPause,
  onResume,
  onCancel,
  onClearHistory,
}: TransfersPageProps) {
  const hasTerminal = transfers.some(
    (t) => t.status === "completed" || t.status === "cancelled" || t.status === "failed"
  );

  return (
    <div className="page">
      <div className="page-header">
        <div>
          <h1>Transfers</h1>
          <p className="muted">
            Unified queue for USB (AFC) and Wi-Fi streams. Partial files stay as .part until done.
          </p>
        </div>
        <button
          type="button"
          className="btn"
          disabled={!hasTerminal}
          onClick={onClearHistory}
        >
          Clear History
        </button>
      </div>

      {transfers.length === 0 ? (
        <section className="card">
          <p className="muted">No transfers yet.</p>
        </section>
      ) : (
        <div className="transfer-list">
          {transfers.map((item) => {
            const pct =
              item.totalBytes && item.totalBytes > 0
                ? Math.min(100, Math.round((item.transferredBytes / item.totalBytes) * 100))
                : item.status === "completed"
                  ? 100
                  : 0;

            return (
              <div key={item.id} className="card transfer-card">
                <div className="transfer-top">
                  <div>
                    <div className="device-title">
                      <span className={`conn-tag ${item.transport}`}>
                        {item.transport.toUpperCase()}
                      </span>
                      <strong>{item.fileName}</strong>
                      <span className={`status-tag ${item.status}`}>
                        {STATUS_LABELS[item.status]}
                      </span>
                    </div>
                    <div className="muted small">
                      From {item.deviceName} • {formatTimestamp(item.updatedAtMs)}
                    </div>
                  </div>

                  <div className="row-actions">
                    {item.status === "pendingApproval" && (
                      <>
                        <button
                          type="button"
                          className="btn primary small"
                          onClick={() => onRespondWifi(item.id, true)}
                        >
                          Accept
                        </button>
                        <button
                          type="button"
                          className="btn danger small"
                          onClick={() => onRespondWifi(item.id, false)}
                        >
                          Reject
                        </button>
                      </>
                    )}
                    {item.status === "active" && (
                      <button
                        type="button"
                        className="btn small"
                        onClick={() => onPause(item.id)}
                      >
                        Pause
                      </button>
                    )}
                    {item.status === "paused" && (
                      <button
                        type="button"
                        className="btn primary small"
                        onClick={() => onResume(item.id)}
                      >
                        Resume
                      </button>
                    )}
                    {(item.status === "queued" ||
                      item.status === "active" ||
                      item.status === "paused") && (
                      <button
                        type="button"
                        className="btn danger small"
                        onClick={() => onCancel(item.id)}
                      >
                        Cancel
                      </button>
                    )}
                  </div>
                </div>

                <div className="progress-track">
                  <div className="progress-fill" style={{ width: `${pct}%` }} />
                </div>

                <div className="transfer-meta mono small">
                  <span>
                    {formatBytes(item.transferredBytes)} / {formatBytes(item.totalBytes)} ({pct}%)
                  </span>
                  <span>
                    {item.status === "active" ? formatSpeed(item.speedBytesPerSec) : ""}
                  </span>
                </div>

                {item.error && (
                  <div className="error-box small">
                    <strong>{item.error.code}:</strong> {item.error.message}
                    {item.error.helpUrl && (
                      <div>
                        <a href={item.error.helpUrl} target="_blank" rel="noreferrer">
                          {item.error.helpUrl}
                        </a>
                      </div>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
