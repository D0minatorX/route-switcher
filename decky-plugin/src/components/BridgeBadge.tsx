import { FaLink, FaUnlink } from "react-icons/fa";
import type { Status } from "../types";

export function BridgeBadge({ bridge }: { bridge: Status["bridge"] }) {
  const linked = bridge.present;
  return (
    <div style={{
      display: "inline-flex", alignItems: "center", gap: 6, padding: "2px 10px",
      borderRadius: 12, fontSize: 12, fontWeight: 600,
      background: linked ? "rgba(91,196,120,0.2)" : "rgba(160,160,160,0.2)",
      color: linked ? "#5bc478" : "#a0a0a0",
    }}>
      {linked ? <FaLink /> : <FaUnlink />}
      {linked ? `Linked to desktop app${bridge.version ? " v" + bridge.version : ""}` : "Standalone"}
    </div>
  );
}
