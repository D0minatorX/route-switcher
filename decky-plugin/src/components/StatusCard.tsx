import { PanelSectionRow } from "@decky/ui";
import { FaShieldAlt, FaWifi, FaEthernet, FaGlobe } from "react-icons/fa";
import type { Status } from "../types";
import { BridgeBadge } from "./BridgeBadge";

export function StatusCard({ status }: { status: Status }) {
  const { vpn, online } = status;
  const dev = vpn.effective ?? "none";
  const Icon = vpn.active ? FaShieldAlt : dev.startsWith("w") ? FaWifi : dev.startsWith("e") ? FaEthernet : FaGlobe;
  const color = !online ? "#e0584e" : vpn.active ? "#5bc478" : "#66c0f4";
  return (
    <PanelSectionRow>
      <div style={{ display: "flex", flexDirection: "column", gap: 8, width: "100%" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
          <Icon size={28} color={color} />
          <div>
            <div style={{ fontSize: 16, fontWeight: 700 }}>
              {vpn.active ? "VPN on" : "VPN off"}
            </div>
            <div style={{ fontSize: 12, opacity: 0.7 }}>
              {online ? `Traffic leaves via ${dev}` : "No internet connection"}
            </div>
          </div>
        </div>
        <BridgeBadge bridge={status.bridge} />
      </div>
    </PanelSectionRow>
  );
}
