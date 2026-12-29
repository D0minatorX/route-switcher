import { ButtonItem, PanelSection, PanelSectionRow, Spinner, showModal, staticClasses } from "@decky/ui";
import { definePlugin, toaster } from "@decky/api";
import { useCallback, useEffect, useRef, useState } from "react";
import { FaRoute } from "react-icons/fa";
import * as api from "./api";
import { AppPickerButton, AppPickerModal } from "./components/AppPicker";
import { DestinationList } from "./components/DestinationList";
import { MixPanel } from "./components/MixPanel";
import { RouteSelector } from "./components/RouteSelector";
import { SplitModeSelector } from "./components/SplitModeSelector";
import { StatusCard } from "./components/StatusCard";
import type { Result, SplitMode, Status, UpdateInfo } from "./types";

function Panel() {
  const [status, setStatus] = useState<Status | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [upd, setUpd] = useState<UpdateInfo | null>(null);
  const [updMsg, setUpdMsg] = useState("");
  const alive = useRef(true);

  const checkNow = async () => {
    setBusy(true); setUpdMsg("Checking...");
    try {
      const u = await api.checkUpdate();
      setUpd(u); setUpdMsg(u.message);
      toaster.toast({ title: "Route Switcher", body: u.message });
    } catch (e) { setUpdMsg("Check failed"); } finally { setBusy(false); }
  };
  const installNow = async () => {
    setBusy(true); setUpdMsg("Updating...");
    try {
      const r = await api.applyUpdate();
      setUpdMsg(r.message);
      toaster.toast({ title: r.ok ? "Route Switcher updated" : "Update failed", body: r.message });
    } catch (e) { setUpdMsg("Update failed"); } finally { setBusy(false); }
  };

  const refresh = useCallback(async () => {
    try { const s = await api.getStatus(); if (alive.current) setStatus(s); } catch { /* keep last */ }
  }, []);

  useEffect(() => {
    alive.current = true;
    refresh();
    const t = setInterval(refresh, 5000); // only while the panel is mounted
    return () => { alive.current = false; clearInterval(t); };
  }, [refresh]);

  const act = async (fn: () => Promise<Result>, title: string) => {
    setBusy(true);
    try {
      const r = await fn();
      toaster.toast({ title: r.ok ? title : "Route Switcher error", body: r.message });
      setError(r.ok ? null : r.message);
      return r.ok;
    } catch (e) {
      toaster.toast({ title: "Route Switcher error", body: String(e) });
      return false;
    } finally { setBusy(false); await refresh(); }
  };

  if (!status) return <PanelSection><PanelSectionRow><Spinner /></PanelSectionRow></PanelSection>;
  const sp = status.split;
  const summary = `${Object.keys(sp.apps).length} apps, ${sp.cidrs.length} destinations${sp.applied ? " (active)" : ""}`;

  return (
    <>
      <PanelSection title="Status"><StatusCard status={status} /></PanelSection>
      <PanelSection title="Connection">
        <RouteSelector value={status.preferred} busy={busy}
          onChange={(v) => act(() => api.setPreference(v), "Connection updated")} />
        <PanelSectionRow>
          <ButtonItem layout="below" disabled={busy} onClick={() => act(api.restorePriorities, "Priorities restored")}>
            Restore original
          </ButtonItem>
        </PanelSectionRow>
      </PanelSection>
      <PanelSection title="Mix connections">
        <MixPanel busy={busy} act={act} />
      </PanelSection>
      <PanelSection title="Split tunnel">
        <SplitModeSelector mode={sp.mode} busy={busy} summary={summary}
          onChange={(m: SplitMode) => act(() => api.setSplitMode(m), "Saved")} />
        {sp.mode !== "off" && (
          <AppPickerButton count={Object.keys(sp.apps).length}
            onOpen={() => showModal(<AppPickerModal />)} />
        )}
      </PanelSection>
      {sp.mode !== "off" && (
        <PanelSection title="Destinations">
          <DestinationList cidrs={sp.cidrs} busy={busy} error={error}
            onAdd={(c) => act(() => api.addDestination(c), "Destination added")}
            onRemove={(c) => act(() => api.removeDestination(c), "Destination removed")} />
        </PanelSection>
      )}
      <PanelSection>
        <PanelSectionRow>
          <ButtonItem layout="below" disabled={busy} onClick={() => act(api.applySplit, "Split tunnel applied")}>
            {busy ? <Spinner /> : "Apply"}
          </ButtonItem>
        </PanelSectionRow>
        <PanelSectionRow>
          <ButtonItem layout="below" disabled={busy || !status.can_undo} onClick={() => act(api.undo, "Undone")}>
            Undo
          </ButtonItem>
        </PanelSectionRow>
      </PanelSection>
      <PanelSection title="Updates">
        <PanelSectionRow>
          <div style={{ fontSize: 12, opacity: 0.8 }}>
            Version {upd?.current ?? "0.0.4"}{updMsg ? ` - ${updMsg}` : ""}
          </div>
        </PanelSectionRow>
        <PanelSectionRow>
          <ButtonItem layout="below" disabled={busy} onClick={checkNow}>Check for updates</ButtonItem>
        </PanelSectionRow>
        {upd?.available && (
          <PanelSectionRow>
            <ButtonItem layout="below" disabled={busy} onClick={installNow}>
              Update to {upd.latest}
            </ButtonItem>
          </PanelSectionRow>
        )}
      </PanelSection>
    </>
  );
}

export default definePlugin(() => ({
  name: "Route Switcher",
  titleView: <div className={staticClasses.Title}>Route Switcher</div>,
  content: <Panel />,
  icon: <FaRoute />,
  onDismount() {},
}));
