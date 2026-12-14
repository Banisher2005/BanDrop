import type { TransferRecord } from "../types/ipc";
import { formatBytes } from "../utils/format";

interface TransferRequestModalProps {
  pending: TransferRecord[];
  onRespond: (transferId: string, accept: boolean) => void;
}

export function TransferRequestModal({
  pending,
  onRespond,
}: TransferRequestModalProps) {
  if (pending.length === 0) {
    return null;
  }

  const next = pending[0];

  return (
    <div className="approval-banner" role="alertdialog" aria-label="Incoming Wi-Fi transfer">
      <div>
        <div className="approval-title">
          Incoming Wi-Fi Transfer ({pending.length} pending)
        </div>
        <div className="approval-detail">
          <strong>{next.fileName}</strong> ({formatBytes(next.totalBytes)}) from{" "}
          <span>{next.deviceName}</span>
        </div>
      </div>
      <div className="row-actions">
        <button
          type="button"
          className="btn primary"
          onClick={() => onRespond(next.id, true)}
        >
          Accept
        </button>
        <button
          type="button"
          className="btn danger"
          onClick={() => onRespond(next.id, false)}
        >
          Reject
        </button>
      </div>
    </div>
  );
}
