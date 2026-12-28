export type Route = "system" | "vpn" | "direct";
export type SplitMode = "off" | "include" | "exclude";
export type MixMode = "off" | "balance" | "gaming";
export interface Uplink { dev: string; via: string | null; kind: string; up: boolean }
export interface MixState {
  mode: MixMode;
  devs: Record<string, { enabled: boolean; weight: number }>;
  uplinks?: Uplink[];
  applied: boolean;
}
export interface Status {
  devices: { name: string; type: string; state: string; connection: string }[];
  vpn: { active: boolean; iface: string | null; effective: string | null };
  online: boolean;
  nm_available: boolean;
  preferred: "system" | "wifi" | "ethernet";
  split: { mode: SplitMode; apps: Record<string, boolean>; cidrs: string[]; applied: boolean };
  mix: MixState;
  app_routes: Record<string, string>;
  bridge: { present: boolean; version: string | null; running: boolean; config_path: string };
  can_undo: boolean;
}
export interface Result { ok: boolean; message: string }
export interface SteamApp { id: string; name: string; route: string }
export interface UpdateInfo { ok: boolean; current: string; latest: string | null; available: boolean; message: string }
