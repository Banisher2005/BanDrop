import { useMemo, useState } from "react";
import {
  ArrowDownLeftIcon,
  ArrowUpRightIcon,
  FolderOpenIcon,
  PauseIcon,
  PlayIcon,
  TransferIcon,
  TrashIcon,
  XIcon,
} from "../components/Icons";
import type { TransferRecord } from "../types/ipc";
import {
  formatBytes,
  formatFullTimestamp,
  formatSpeed,
  formatTimestamp,
} from "../utils/format";

type ActivityFilter = "all" | "active" | "completed" | "issues";

interface ActivityPageProps {
  transfers: TransferRecord[];
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onCancel: (id: string) => void;
  onClearHistory: () => void;
  onRevealFile: (path: string) => void;
  onGoToTransfer: () => void;
}

const STATUS_META: Record<
  TransferRecord["status"],
  { label: string; tone: "accent" | "success" | "warn" | "danger" | "neutral" }
> = {
  pendingApproval: { label: "Waiting for approval", tone: "warn" },
  queued: { label: "Queued", tone: "neutral" },
  active: { label: "Transferring", tone: "accent" },
  paused: { label: "Paused", tone: "warn" },
  completed: { label: "Completed", tone: "success" },
  cancelled: { label: "Cancelled", tone: "neutral" },
  failed: { label: "Failed", tone: "danger" },
};

function matchesFilter(item: TransferRecord, filter: ActivityFilter): boolean {
  switch (filter) {
    case "all":
      return true;
    case "active":
      return (
        item.status === "pendingApproval" ||
        item.status === "queued" ||
        item.status === "active" ||
        item.status === "paused"
      );
    case "completed":
      return item.status === "completed";
    case "issues":
      return item.status === "failed" || item.status === "cancelled";
  }
}

export function ActivityPage({
  transfers,
  onPause,
  onResume,
  onCancel,
  onClearHistory,
  onRevealFile,
  onGoToTransfer,
}: ActivityPageProps) {
  const [filter, setFilter] = useState<ActivityFilter>("all");

  const counts = useMemo(
    () => ({
      all: transfers.length,
      active: transfers.filter((t) => matchesFilter(t, "active")).length,
      completed: transfers.filter((t) => matchesFilter(t, "completed")).length,
      issues: transfers.filter((t) => matchesFilter(t, "issues")).length,
    }),
    [transfers]
  );

  const visibleTransfers = useMemo(
    () => transfers.filter((t) => matchesFilter(t, filter)),
    [transfers, filter]
  );

  const hasTerminal = transfers.some(
    (t) =>
      t.status === "completed" ||
      t.status === "cancelled" ||
      t.status === "failed"
  );

  return (
    <div className="page activity-page">
      <header className="page-top-bar">
        <div>
          <h1>Activity</h1>
          <p className="page-subtitle">
            Live queue and recent file transfers across USB and Wi-Fi.
          </p>
        </div>

        <button
          type="button"
          className="btn small"
          disabled={!hasTerminal}
          onClick={onClearHistory}
        >
          <TrashIcon size={14} />
          <span>Clear completed</span>
        </button>
      </header>

      {transfers.length > 0 && (
        <div className="filter-bar" role="tablist" aria-label="Filter transfers">
          {(
            [
              { id: "all", label: "All", count: counts.all },
              { id: "active", label: "Active", count: counts.active },
              { id: "completed", label: "Completed", count: counts.completed },
              { id: "issues", label: "Issues", count: counts.issues },
            ] as const
          ).map((tab) => (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={filter === tab.id}
              className={`filter-pill ${filter === tab.id ? "active" : ""}`}
              onClick={() => setFilter(tab.id)}
            >
              <span>{tab.label}</span>
              <span className="filter-pill-count tabular-num">{tab.count}</span>
            </button>
          ))}
        </div>
      )}

      {transfers.length === 0 ? (
        <section className="panel empty-state-panel">
          <span className="empty-state-badge">
            <TransferIcon size={22} />
          </span>
          <h2>No transfers yet</h2>
          <p>
            Plug in your iPhone with a USB cable or scan the Wi-Fi Drop QR code to start copying
            photos and files.
          </p>
          <button type="button" className="btn primary" onClick={onGoToTransfer}>
            Go to Transfer
          </button>
        </section>
      ) : visibleTransfers.length === 0 ? (
        <section className="panel empty-state-panel compact">
          <p>
            {filter === "active"
              ? "No active transfers right now."
              : filter === "completed"
                ? "No completed transfers yet."
                : "No failed or cancelled transfers."}
          </p>
          <button
            type="button"
            className="btn small"
            onClick={() => setFilter("all")}
          >
            Show all activity
          </button>
        </section>
      ) : (
        <section className="activity-list" aria-label="Transfer items">
          {visibleTransfers.map((item) => {
            const isSend = item.direction === "send";
            const statusMeta = STATUS_META[item.status];
            const pct =
              item.totalBytes && item.totalBytes > 0
                ? Math.min(
                    100,
                    Math.round((item.transferredBytes / item.totalBytes) * 100)
                  )
                : item.status === "completed"
                  ? 100
                  : 0;
            const showProgress =
              item.status === "active" ||
              item.status === "queued" ||
              item.status === "paused";

            return (
              <article key={item.id} className="activity-row">
                <div className="activity-row-top">
                  <div className="activity-row-lead">
                    <span
                      className={`activity-dir-icon ${isSend ? "send" : "receive"}`}
                      title={isSend ? "Sent from PC to iPhone" : "Copied from iPhone to PC"}
                    >
                      {isSend ? (
                        <ArrowUpRightIcon size={16} />
                      ) : (
                        <ArrowDownLeftIcon size={16} />
                      )}
                    </span>

                    <div className="activity-row-main">
                      <div className="activity-title-line">
                        <strong className="activity-filename" title={item.fileName}>
                          {item.fileName}
                        </strong>

                        <span className={`status-pill ${statusMeta.tone}`}>
                          {statusMeta.label}
                        </span>

                        {item.convertedFrom && (
                          <span
                            className="converted-chip"
                            title={`Converted from ${item.convertedFrom} to standard JPG for Windows compatibility`}
                          >
                            {item.convertedFrom} → JPG
                          </span>
                        )}
                      </div>

                      <div className="activity-meta-line tabular-num">
                        <span>{isSend ? "PC to iPhone" : "iPhone to PC"}</span>
                        <span aria-hidden="true">·</span>
                        <span>{item.transport === "usb" ? "USB" : "Wi-Fi"}</span>
                        <span aria-hidden="true">·</span>
                        <span>{item.deviceName}</span>
                        <span aria-hidden="true">·</span>
                        <span>
                          {item.status === "completed"
                            ? formatBytes(item.totalBytes ?? item.transferredBytes)
                            : `${formatBytes(item.transferredBytes)} / ${formatBytes(item.totalBytes)}`}
                        </span>
                        {item.status === "active" && item.speedBytesPerSec > 0 && (
                          <>
                            <span aria-hidden="true">·</span>
                            <span className="activity-speed">
                              {formatSpeed(item.speedBytesPerSec)}
                            </span>
                          </>
                        )}
                        <span aria-hidden="true">·</span>
                        <span title={formatFullTimestamp(item.updatedAtMs)}>
                          {formatTimestamp(item.updatedAtMs)}
                        </span>
                      </div>
                    </div>
                  </div>

                  <div className="activity-row-actions">
                    {item.status === "active" && (
                      <button
                        type="button"
                        className="btn small"
                        onClick={() => onPause(item.id)}
                      >
                        <PauseIcon size={14} />
                        <span>Pause</span>
                      </button>
                    )}

                    {item.status === "paused" && (
                      <button
                        type="button"
                        className="btn primary small"
                        onClick={() => onResume(item.id)}
                      >
                        <PlayIcon size={14} />
                        <span>Resume</span>
                      </button>
                    )}

                    {(item.status === "queued" ||
                      item.status === "active" ||
                      item.status === "paused") && (
                      <button
                        type="button"
                        className="btn subtle-danger small"
                        onClick={() => onCancel(item.id)}
                      >
                        <XIcon size={14} />
                        <span>Cancel</span>
                      </button>
                    )}

                    {item.status === "completed" && !isSend && item.destPath && (
                      <button
                        type="button"
                        className="btn small"
                        onClick={() => onRevealFile(item.destPath!)}
                      >
                        <FolderOpenIcon size={14} />
                        <span>Show in folder</span>
                      </button>
                    )}
                  </div>
                </div>

                {showProgress && (
                  <div className="activity-progress-row">
                    <div className="progress-track">
                      <div
                        className={`progress-fill ${
                          item.status === "paused"
                            ? "paused"
                            : item.status === "queued"
                              ? "indeterminate"
                              : ""
                        }`}
                        style={{
                          width: item.status === "queued" ? "16%" : `${pct}%`,
                        }}
                      />
                    </div>
                    <span className="progress-pct tabular-num">{pct}%</span>
                  </div>
                )}

                {item.error && (
                  <div className="inline-error compact">
                    <span>
                      <strong>{item.error.code}:</strong> {item.error.message}
                    </span>
                    {item.error.helpUrl && (
                      <a
                        href={item.error.helpUrl}
                        target="_blank"
                        rel="noreferrer"
                        className="link-inline"
                      >
                        Open guide
                      </a>
                    )}
                  </div>
                )}
              </article>
            );
          })}
        </section>
      )}
    </div>
  );
}
