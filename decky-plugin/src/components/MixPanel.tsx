import { ButtonItem, DropdownItem, PanelSectionRow, SliderField, ToggleField } from "@decky/ui";
import { useEffect, useState } from "react";
import * as api from "../api";
import type { MixMode, MixState, Result } from "../types";

const MODES = [
  { data: "off", label: "Off" },
  { data: "balance", label: "Balance" },
  { data: "gaming", label: "Gaming (fastest first, others backup)" },
];

export function MixPanel(props: { busy: boolean; act: (fn: () => Promise<Result>, title: string) => Promise<boolean> }) {
  const [mix, setMix] = useState<MixState | null>(null);
  useEffect(() => { api.getMix().then(setMix).catch(() => {}); }, []);
  if (!mix) return null;
  const ups = mix.uplinks ?? [];
  const save = async (m: MixState) => { setMix(m); try { await api.setMix(m.mode, m.devs); } catch { /* ignore */ } };
  const selected = ups.filter((u) => mix.devs[u.dev]?.enabled).length;
  const cannot = props.busy || (mix.mode === "balance" && selected < 2);
  return (
    <>
      <PanelSectionRow>
        <DropdownItem label="Mode" rgOptions={MODES} selectedOption={mix.mode} disabled={props.busy}
          onChange={(o) => save({ ...mix, mode: o.data as MixMode })} />
      </PanelSectionRow>
      {mix.mode === "balance" && ups.map((u) => {
        const d = mix.devs[u.dev] ?? { enabled: false, weight: 1 };
        return (
          <div key={u.dev}>
            <PanelSectionRow>
              <ToggleField label={`${u.dev} (${u.kind})`} checked={d.enabled} disabled={props.busy}
                onChange={(on) => save({ ...mix, devs: { ...mix.devs, [u.dev]: { ...d, enabled: on } } })} />
            </PanelSectionRow>
            {mix.mode === "balance" && d.enabled && (
              <PanelSectionRow>
                <SliderField label="Weight" min={1} max={10} step={1} value={d.weight} showValue
                  onChange={(v) => save({ ...mix, devs: { ...mix.devs, [u.dev]: { ...d, weight: v } } })} />
              </PanelSectionRow>
            )}
          </div>
        );
      })}
      <PanelSectionRow>
        <ButtonItem layout="below" disabled={cannot}
          onClick={async () => { await save(mix); await props.act(api.applyMix, "Mix applied"); setMix(await api.getMix()); }}>
          Apply mix
        </ButtonItem>
      </PanelSectionRow>
      <PanelSectionRow>
        <div style={{ fontSize: 12, opacity: 0.8 }}>
          One game stream uses one link; mixing helps with several connections. Balance drops back to normal routing if a link or the VPN changes.
        </div>
      </PanelSectionRow>
    </>
  );
}
