import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AfcEntry,
  AfcScope,
  AppSettings,
  PreviewResult,
  SharedApp,
  TransferRecord,
  UiError,
  UnifiedDevice,
  UsbDeleteResult,
  WifiServerStatus,
} from "../types/ipc";

export function asUiError(err: unknown): UiError {
  if (typeof err === "object" && err !== null && "message" in err && "code" in err) {
    return err as UiError;
  }
  return {
    code: "UNKNOWN_ERROR",
    message: err instanceof Error ? err.message : String(err),
    recoverable: true,
  };
}

export const api = {
  listDevices: (forceRefresh?: boolean) =>
    invoke<UnifiedDevice[]>("list_devices", { forceRefresh }),
  pairUsbDevice: (deviceId: string) =>
    invoke<UnifiedDevice>("pair_usb_device", { deviceId }),
  listUsbApps: (deviceId: string) =>
    invoke<SharedApp[]>("list_usb_apps", { deviceId }),
  browseAfc: (deviceId: string, scope: AfcScope, path: string) =>
    invoke<AfcEntry[]>("browse_afc", { deviceId, scope, path }),
  browseUsbPhotos: (deviceId: string) =>
    invoke<AfcEntry[]>("browse_usb_photos", { deviceId }),
  getUsbPreview: (
    deviceId: string,
    scope: AfcScope,
    remotePath: string,
    maxDimension?: number
  ) =>
    invoke<PreviewResult>("get_usb_preview", {
      deviceId,
      scope,
      remotePath,
      maxDimension,
    }),
  enqueueUsbDownloads: (
    deviceId: string,
    deviceName: string,
    scope: AfcScope,
    remotePaths: string[],
    destDir?: string
  ) =>
    invoke<TransferRecord[]>("enqueue_usb_downloads", {
      deviceId,
      deviceName,
      scope,
      remotePaths,
      destDir,
    }),
  enqueueUsbUploads: (
    deviceId: string,
    deviceName: string,
    bundleId: string,
    localPaths: string[],
    targetDir?: string
  ) =>
    invoke<TransferRecord[]>("enqueue_usb_uploads", {
      deviceId,
      deviceName,
      bundleId,
      targetDir,
      localPaths,
    }),
  deleteUsbItems: (
    deviceId: string,
    scope: AfcScope,
    remotePaths: string[]
  ) =>
    invoke<UsbDeleteResult>("delete_usb_items", {
      deviceId,
      scope,
      remotePaths,
    }),
  revealInExplorer: (path: string) =>
    invoke<void>("reveal_in_explorer", { path }),
  configureWifiFirewall: () =>
    invoke<void>("configure_wifi_firewall"),

  startWifiServer: (port?: number) =>
    invoke<WifiServerStatus>("start_wifi_server", { port }),
  stopWifiServer: () => invoke<WifiServerStatus>("stop_wifi_server"),
  getWifiStatus: () => invoke<WifiServerStatus>("get_wifi_status"),
  selectWifiAddress: (ip: string) =>
    invoke<WifiServerStatus>("select_wifi_address", { ip }),
  startPcHotspot: () => invoke<WifiServerStatus>("start_pc_hotspot"),
  stopPcHotspot: () => invoke<WifiServerStatus>("stop_pc_hotspot"),
  openHotspotSettings: () => invoke<void>("open_hotspot_settings"),
  respondWifiTransfer: (transferId: string, accept: boolean) =>
    invoke<TransferRecord>("respond_wifi_transfer", { transferId, accept }),

  listTransfers: () => invoke<TransferRecord[]>("list_transfers"),
  pauseTransfer: (transferId: string) =>
    invoke<TransferRecord>("pause_transfer", { transferId }),
  resumeTransfer: (transferId: string) =>
    invoke<TransferRecord>("resume_transfer", { transferId }),
  cancelTransfer: (transferId: string) =>
    invoke<TransferRecord>("cancel_transfer", { transferId }),
  clearTransferHistory: () => invoke<void>("clear_transfer_history"),

  getSettings: () => invoke<AppSettings>("get_settings"),
  updateSettings: (settings: AppSettings) =>
    invoke<AppSettings>("update_settings", { settings }),

  onTransferUpdated: (cb: (record: TransferRecord) => void): Promise<UnlistenFn> =>
    listen<TransferRecord>("transfer-updated", (event) => cb(event.payload)),
  onWifiStatusUpdated: (
    cb: (status: WifiServerStatus) => void
  ): Promise<UnlistenFn> =>
    listen<WifiServerStatus>("wifi-status-updated", (event) =>
      cb(event.payload)
    ),

  pickFolder: async (defaultPath?: string): Promise<string | null> => {
    const selected = await open({
      directory: true,
      multiple: false,
      defaultPath,
      title: "Select Destination Folder",
    });
    return typeof selected === "string" ? selected : null;
  },

  pickFiles: async (): Promise<string[]> => {
    const sel = await open({
      directory: false,
      multiple: true,
      title: "Select Files to Send to iPhone",
    });
    if (!sel) return [];
    return Array.isArray(sel) ? sel : [sel];
  },
};
