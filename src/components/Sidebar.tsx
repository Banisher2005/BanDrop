export type NavTab = "devices" | "browse" | "transfers" | "settings";

interface SidebarProps {
  activeTab: NavTab;
  onSelect: (tab: NavTab) => void;
  activeTransferCount: number;
  pendingCount: number;
  wifiRunning: boolean;
}

const NAV_ITEMS: { id: NavTab; label: string }[] = [
  { id: "devices", label: "Devices" },
  { id: "browse", label: "Browse iPhone" },
  { id: "transfers", label: "Transfers" },
  { id: "settings", label: "Settings" },
];

export function Sidebar({
  activeTab,
  onSelect,
  activeTransferCount,
  pendingCount,
  wifiRunning,
}: SidebarProps) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="brand-title">PhoneBridge</div>
        <div className="brand-sub">iPhone to Windows</div>
      </div>

      <nav className="nav-list" aria-label="Main navigation">
        {NAV_ITEMS.map((item) => {
          const isActive = activeTab === item.id;
          const badge =
            item.id === "transfers" && (pendingCount > 0 || activeTransferCount > 0)
              ? pendingCount + activeTransferCount
              : null;
          return (
            <button
              key={item.id}
              type="button"
              className={`nav-btn ${isActive ? "active" : ""}`}
              onClick={() => onSelect(item.id)}
            >
              <span>{item.label}</span>
              {badge !== null && <span className="badge">{badge}</span>}
            </button>
          );
        })}
      </nav>

      <div className="sidebar-footer">
        <div className="pill-row">
          <span className={`dot ${wifiRunning ? "online" : "offline"}`} />
          <span>Wi-Fi {wifiRunning ? "Listening" : "Stopped"}</span>
        </div>
        <div className="muted small">64 KiB streaming • Local only</div>
      </div>
    </aside>
  );
}
