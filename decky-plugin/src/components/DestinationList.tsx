import { ButtonItem, PanelSectionRow, TextField } from "@decky/ui";
import { useState } from "react";
import { FaPlus, FaTimes } from "react-icons/fa";

export function DestinationList(props: {
  cidrs: string[]; busy: boolean; error: string | null;
  onAdd: (c: string) => Promise<boolean>; onRemove: (c: string) => void;
}) {
  const [text, setText] = useState("");
  return (
    <>
      {props.cidrs.map((c) => (
        <PanelSectionRow key={c}>
          <ButtonItem layout="inline" label={c} disabled={props.busy} onClick={() => props.onRemove(c)}>
            <FaTimes /> Remove
          </ButtonItem>
        </PanelSectionRow>
      ))}
      <PanelSectionRow>
        <TextField label="IP or CIDR" description={props.error ?? "e.g. 203.0.113.0/24"}
          value={text} onChange={(e) => setText(e.target.value)} />
      </PanelSectionRow>
      <PanelSectionRow>
        <ButtonItem layout="below" disabled={props.busy || !text.trim()}
          onClick={async () => { if (await props.onAdd(text)) setText(""); }}>
          <FaPlus /> Add destination
        </ButtonItem>
      </PanelSectionRow>
    </>
  );
}
