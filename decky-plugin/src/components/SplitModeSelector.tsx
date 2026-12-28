import { DropdownItem, PanelSectionRow, ToggleField } from "@decky/ui";
import type { SplitMode } from "../types";

const MODES = [
  { data: "include", label: "Only selected via VPN" },
  { data: "exclude", label: "Everything via VPN except selected" },
];

export function SplitModeSelector(props: {
  mode: SplitMode; busy: boolean; summary: string; onChange: (m: SplitMode) => void;
}) {
  const enabled = props.mode !== "off";
  return (
    <>
      <PanelSectionRow>
        <ToggleField
          label="Split tunnel"
          description={props.summary}
          checked={enabled}
          disabled={props.busy}
          onChange={(on) => props.onChange(on ? "exclude" : "off")}
        />
      </PanelSectionRow>
      {enabled && (
        <PanelSectionRow>
          <DropdownItem
            label="Mode"
            rgOptions={MODES}
            selectedOption={props.mode}
            disabled={props.busy}
            onChange={(o) => props.onChange(o.data as SplitMode)}
          />
        </PanelSectionRow>
      )}
    </>
  );
}
