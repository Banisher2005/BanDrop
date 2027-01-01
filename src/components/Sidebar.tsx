import {
  ActivityIcon,
  BanDropLogo,
  BookHelpIcon,
  MoonIcon,
  SettingsIcon,
  SunIcon,
  TransferIcon,
} from "./Icons";

export type NavTab = "transfer" | "activity" | "how-it-works" | "settings";

interface SidebarProps {
  activeTab: NavTab;
  onSelect: (tab: NavTab) => void;
  activityBadgeCount: number;
  usbConnected: boolean;
  wifiRunning: boolean;
  resolvedTheme: "light" | "dark";
  onToggleTheme: () => void;
}

export function Sidebar({
  activeTab,
  onSelect,
  activityBadgeCount,
  usbConnected,
  wifiRunning,
  resolvedTheme,
  onToggleTheme,
}: SidebarProps) {
  return (
    <aside className="sidebar">
      <div className="sidebar-top">
        <div className="brand">
          <BanDropLogo size={30} />
          <div className="brand-copy">
            <span className="brand-title">BanDrop</span>
            <span className="brand-sub">iPhone &amp; Windows</span>
          </div>
        </div>

        <nav className="nav-list" aria-label="Primary navigation">
          <button
            type="button"
            className={`nav-btn ${activeTab === "transfer" ? "active" : ""}`}
            aria-current={activeTab === "transfer" ? "page" : undefined}
            onClick={() => onSelect("transfer")}
          >
            <span className="nav-btn-lead">
              <TransferIcon size={18} />
              <span>Transfer</span>
            </span>
            {usbConnected && (
              <span
                className="status-dot online"
                title="iPhone connected over USB"
                aria-label="iPhone connected over USB"
              />
            )}
          </button>

          <button
            type="button"
            className={`nav-btn ${activeTab === "activity" ? "active" : ""}`}
            aria-current={activeTab === "activity" ? "page" : undefined}
            onClick={() => onSelect("activity")}
          >
            <span className="nav-btn-lead">
              <ActivityIcon size={18} />
              <span>Activity</span>
            </span>
            {activityBadgeCount > 0 && (
              <span className="nav-badge">{activityBadgeCount}</span>
            )}
          </button>

          <button
            type="button"
            className={`nav-btn ${activeTab === "how-it-works" ? "active" : ""}`}
            aria-current={activeTab === "how-it-works" ? "page" : undefined}
            onClick={() => onSelect("how-it-works")}
          >
            <span className="nav-btn-lead">
              <BookHelpIcon size={18} />
              <span>How It Works</span>
            </span>
          </button>
        </nav>
      </div>

      <div className="sidebar-footer">
        <button
          type="button"
          className={`nav-btn ${activeTab === "settings" ? "active" : ""}`}
          aria-current={activeTab === "settings" ? "page" : undefined}
          onClick={() => onSelect("settings")}
        >
          <span className="nav-btn-lead">
            <SettingsIcon size={18} />
            <span>Settings</span>
          </span>
        </button>

        <div className="sidebar-meta-row">
          <div className="wifi-pill" title={wifiRunning ? "Wi-Fi Drop is listening" : "Wi-Fi Drop is off"}>
            <span className={`status-dot ${wifiRunning ? "online" : "offline"}`} />
            <span>{wifiRunning ? "Wi-Fi ready" : "Wi-Fi off"}</span>
          </div>

          <button
            type="button"
            className="icon-btn"
            onClick={onToggleTheme}
            aria-label={
              resolvedTheme === "light" ? "Switch to dark mode" : "Switch to light mode"
            }
            title={
              resolvedTheme === "light" ? "Switch to dark mode" : "Switch to light mode"
            }
          >
            {resolvedTheme === "light" ? <MoonIcon size={16} /> : <SunIcon size={16} />}
          </button>
        </div>
      </div>
    </aside>
  );
}
