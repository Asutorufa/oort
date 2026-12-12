import { createContext } from "react";

/** Titles of the sessions a chat exchanged handoffs with, and how it opens files. */
export const HandoffPeersContext = createContext<{ titles: ReadonlyMap<string, string>; openFile: (path: string) => void }>({ titles: new Map(), openFile: () => {} });
