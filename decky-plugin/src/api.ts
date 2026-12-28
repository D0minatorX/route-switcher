import { callable } from "@decky/api";
import type { Result, UpdateInfo, SplitMode, Status, SteamApp } from "./types";

export const getStatus = callable<[], Status>("get_status");
export const setPreference = callable<[string], Result>("set_preference");
export const restorePriorities = callable<[], Result>("restore_priorities");
export const setSplitMode = callable<[SplitMode], Result>("set_split_mode");
export const addDestination = callable<[string], Result>("add_destination");
export const removeDestination = callable<[string], Result>("remove_destination");
export const applySplit = callable<[], Result>("apply_split");
export const clearSplit = callable<[], Result>("clear_split");
export const undo = callable<[], Result>("undo");
export const listApps = callable<[], SteamApp[]>("list_apps");
export const setAppRoute = callable<[string, string], Result>("set_app_route");
export const checkUpdate = callable<[], UpdateInfo>("check_update");
export const applyUpdate = callable<[], Result>("apply_update");
