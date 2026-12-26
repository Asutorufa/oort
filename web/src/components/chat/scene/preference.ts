import { useSyncExternalStore } from "react";
import { parsePreference, type ScenePreference } from "./scenes";

const STORAGE_KEY = "oort.chatScene";
const listeners = new Set<() => void>();

function read(): ScenePreference {
  try {
    return parsePreference(localStorage.getItem(STORAGE_KEY));
  } catch {
    return "off";
  }
}

let current = read();

function adopt(next: ScenePreference) {
  current = next;
  listeners.forEach((l) => l());
}

window.addEventListener("storage", (e) => e.key === STORAGE_KEY && adopt(parsePreference(e.newValue)));

export function setScenePreference(next: ScenePreference) {
  try {
    localStorage.setItem(STORAGE_KEY, next);
  } catch {
    // Blocked storage: it holds until the page is closed.
  }
  adopt(next);
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

export const useScenePreference = () => useSyncExternalStore(subscribe, () => current);
