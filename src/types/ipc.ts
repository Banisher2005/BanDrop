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
  modelName?: string | null;
  iosVersion?: string | null;
  batteryPercent?: number | null;
  batteryCharging?: boolean | null;
  totalBytes?: number | null;
  freeBytes?: number | null;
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

export interface PreviewResult {
  dataUrl: string;
  width: number;
  height: number;
  format: string;
}

export interface UsbDeleteFailure {
  path: string;
  name: string;
  reason: string;
}

export interface UsbDeleteResult {
  deletedPaths: string[];
  failed: UsbDeleteFailure[];
}

export type WifiNetworkKind =
  | "pcHotspot"
  | "phoneHotspot"
  | "wifi"
  | "ethernet"
  | "other";

export interface WifiAddressOption {
  ip: string;
  interfaceName: string;
  label: string;
  kind: WifiNetworkKind;
  recommended: boolean;
}

export interface PcHotspotStatus {
  supported: boolean;
  active: boolean;
  ssid?: string | null;
  passphrase?: string | null;
  wifiQrSvg?: string | null;
  clientCount: number;
  ip?: string | null;
  startedByApp: boolean;
}

export interface WifiServerStatus {
  running: boolean;
  url?: string | null;
  qrSvg?: string | null;
  sessionToken?: string | null;
  lanIp?: string | null;
  wifiSsid?: string | null;
  networkKind?: WifiNetworkKind | null;
  availableAddresses: WifiAddressOption[];
  hotspot: PcHotspotStatus;
  port: number;
  mdnsService?: string | null;
  firewallHint: string;
}

export type TransferTransport = "usb" | "wifi";

export type TransferDirection = "receive" | "send";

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
  direction: TransferDirection;
  deviceId: string;
  deviceName: string;
  fileName: string;
  destPath?: string | null;
  convertedFrom?: string | null;
  totalBytes?: number | null;
  transferredBytes: number;
  speedBytesPerSec: number;
  status: TransferStatus;
  error?: UiError | null;
  createdAtMs: number;
  updatedAtMs: number;
}

export type ThemePreference = "light" | "dark" | "system";

export interface AppSettings {
  downloadDir: string;
  wifiPort: number;
  wifiAutoStart: boolean;
  mdnsEnabled: boolean;
  theme: ThemePreference;
  autoConvertHeic: boolean;
}
