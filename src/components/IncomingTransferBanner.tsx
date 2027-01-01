import type { TransferRecord } from "../types/ipc";
import { formatBytes } from "../utils/format";
import { DownloadIcon, WifiIcon, XIcon } from "./Icons";

interface IncomingTransferBannerProps {
  pending: TransferRecord[];
  onRespond: (transferId: string, accept: boolean) => void;
}

export function IncomingTransferBanner({
  pending,
  onRespond,
}: IncomingTransferBannerProps) {
  if (pending.length === 0) {
    return null;
  }

  const next = pending[0];
  const remaining = pending.length - 1;

  return (
    <section
      className="incoming-banner"
      role="alertdialog"
      aria-label="Incoming Wi-Fi file transfer"
    >
      <div className="incoming-banner-lead">
        <div className="incoming-banner-icon">
          <WifiIcon size={18} />
        </div>
        <div className="incoming-banner-copy">
          <div className="incoming-banner-title">
            <span>Incoming file from {next.deviceName}</span>
            {remaining > 0 && (
              <span className="pill-neutral">+{remaining} more waiting</span>
            )}
          </div>
          <div className="incoming-banner-detail">
            <strong className="truncate-name" title={next.fileName}>
              {next.fileName}
            </strong>
            <span className="tabular-num">{formatBytes(next.totalBytes)}</span>
          </div>
        </div>
      </div>

      <div className="incoming-banner-actions">
        <button
          type="button"
          className="btn primary"
          onClick={() => onRespond(next.id, true)}
        >
          <DownloadIcon size={15} />
          <span>Save to PC</span>
        </button>
        <button
          type="button"
          className="btn subtle-danger"
          onClick={() => onRespond(next.id, false)}
        >
          <XIcon size={15} />
          <span>Decline</span>
        </button>
      </div>
    </section>
  );
}
