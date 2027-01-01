import type { TransferRecord } from "../types/ipc";
import { formatBytes, formatSpeed } from "../utils/format";
import { ArrowDownLeftIcon, ArrowUpRightIcon, ChevronRightIcon } from "./Icons";

interface DockedTransferBarProps {
  transfers: TransferRecord[];
  onViewActivity: () => void;
}

export function DockedTransferBar({
  transfers,
  onViewActivity,
}: DockedTransferBarProps) {
  const activeList = transfers.filter(
    (t) => t.status === "active" || t.status === "queued"
  );

  if (activeList.length === 0) {
    return null;
  }

  const current =
    activeList.find((t) => t.status === "active") ?? activeList[0];
  const moreCount = activeList.length - 1;
  const pct =
    current.totalBytes && current.totalBytes > 0
      ? Math.min(100, Math.round((current.transferredBytes / current.totalBytes) * 100))
      : 0;
  const isSend = current.direction === "send";

  return (
    <aside className="docked-transfer-bar" aria-live="polite" aria-label="Active transfer">
      <div className="docked-bar-main">
        <div className="docked-bar-top">
          <span className={`direction-chip ${isSend ? "send" : "receive"}`}>
            {isSend ? <ArrowUpRightIcon size={13} /> : <ArrowDownLeftIcon size={13} />}
            <span>{isSend ? "PC → iPhone" : "iPhone → PC"}</span>
          </span>
          <span className="docked-bar-file truncate-name" title={current.fileName}>
            {current.fileName}
          </span>
          {moreCount > 0 && (
            <span className="pill-neutral tabular-num">+{moreCount} queued</span>
          )}
        </div>

        <div className="docked-bar-progress-row">
          <div className="progress-track slim">
            <div
              className={`progress-fill ${current.status === "queued" ? "indeterminate" : ""}`}
              style={{ width: current.status === "queued" ? "18%" : `${pct}%` }}
            />
          </div>
          <span className="docked-bar-stats tabular-num">
            {current.status === "active" ? (
              <>
                {formatBytes(current.transferredBytes)} / {formatBytes(current.totalBytes)}
                {current.speedBytesPerSec > 0 && ` · ${formatSpeed(current.speedBytesPerSec)}`}
              </>
            ) : (
              "Queued…"
            )}
          </span>
        </div>
      </div>

      <button type="button" className="btn small" onClick={onViewActivity}>
        <span>View Activity</span>
        <ChevronRightIcon size={14} />
      </button>
    </aside>
  );
}
