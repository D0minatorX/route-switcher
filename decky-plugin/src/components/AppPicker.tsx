import { ButtonItem, DropdownItem, ModalRoot, PanelSectionRow, TextField } from "@decky/ui";
import { useEffect, useState } from "react";
import { listApps, setAppRoute } from "../api";
import type { SteamApp } from "../types";

const ROUTES = [
  { data: "system", label: "System" },
  { data: "vpn", label: "VPN" },
  { data: "direct", label: "Bypass VPN" },
];

export function AppPickerModal({ closeModal }: { closeModal?: () => void }) {
  const [apps, setApps] = useState<SteamApp[] | null>(null);
  const [q, setQ] = useState("");
  useEffect(() => { listApps().then(setApps); }, []);
  const shown = (apps ?? []).filter((a) => a.name.toLowerCase().includes(q.toLowerCase()));
  return (
    <ModalRoot onCancel={closeModal} onOK={closeModal}>
      <h2>Choose apps</h2>
      <TextField label="Search" value={q} onChange={(e) => setQ(e.target.value)} />
      {apps === null && <div>Loading...</div>}
      {apps !== null && shown.length === 0 && <div>No Steam games found.</div>}
      {shown.map((a) => (
        <DropdownItem key={a.id} label={a.name} rgOptions={ROUTES} selectedOption={a.route}
          onChange={async (o) => {
            await setAppRoute(a.id, o.data as string);
            setApps((cur) => (cur ?? []).map((x) => (x.id === a.id ? { ...x, route: o.data as string } : x)));
          }} />
      ))}
      <ButtonItem onClick={closeModal}>Done</ButtonItem>
    </ModalRoot>
  );
}

export function AppPickerButton({ onOpen, count }: { onOpen: () => void; count: number }) {
  return (
    <PanelSectionRow>
      <ButtonItem layout="below" onClick={onOpen}>
        Choose apps{count ? ` (${count})` : ""}
      </ButtonItem>
    </PanelSectionRow>
  );
}
