export interface UiError {
  code: string;
  message: string;
  helpUrl?: string | null;
  recoverable: boolean;
}

export type DeviceConnectionType = "usb" | "wifi";

export type DeviceTrustState =
  | "trusted"
  | "trustRequired"
  | "locked"
  | "usbDriverRequired"
  | "wifiReady";

export interface UnifiedDevice {
  id: string;
  name: string;
  connectionType: DeviceConnectionType;
  trustState: DeviceTrustState;
  udid?: string | null;
  helpUrl?: string | null;
  detail?: string | null;
}

export interface SharedApp {
  bundleId: string;
  name: string;
}

export type AfcScope =
  | { kind: "media" }
  | { kind: "appDocuments"; bundleId: string };

export interface AfcEntry {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  modifiedMs?: number | null;
}

export interface WifiServerStatus {
  running: boolean;
  url?: string | null;
  qrSvg?: string | null;
  sessionToken?: string | null;
  lanIp?: string | null;
  port: number;
  mdnsService?: string | null;
  firewallHint: string;
}

export type TransferTransport = "usb" | "wifi";

export type TransferStatus =
  | "pendingApproval"
  | "queued"
  | "active"
  | "paused"
  | "completed"
  | "cancelled"
  | "failed";

export interface TransferRecord {
  id: string;
  transport: TransferTransport;
  deviceId: string;
  deviceName: string;
  fileName: string;
  destPath?: string | null;
  totalBytes?: number | null;
  transferredBytes: number;
  speedBytesPerSec: number;
  status: TransferStatus;
  error?: UiError | null;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface AppSettings {
  downloadDir: string;
  wifiPort: number;
  wifiAutoStart: boolean;
  mdnsEnabled: boolean;
}
