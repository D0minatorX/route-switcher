import { DropdownItem, PanelSectionRow } from "@decky/ui";

const OPTIONS = [
  { data: "system", label: "Auto (system)" },
  { data: "wifi", label: "Prefer Wi-Fi" },
  { data: "ethernet", label: "Prefer Ethernet" },
];

export function RouteSelector(props: { value: string; busy: boolean; onChange: (v: string) => void }) {
  return (
    <PanelSectionRow>
      <DropdownItem
        label="Connection"
        rgOptions={OPTIONS}
        selectedOption={props.value}
        disabled={props.busy}
        onChange={(o) => props.onChange(o.data as string)}
      />
    </PanelSectionRow>
  );
}
