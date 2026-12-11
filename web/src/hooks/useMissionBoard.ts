import { useEffect, useReducer, useState } from "react";
import { missionControl, type BoardEvent } from "../api/missionControl";
import { applyBoardEvent, EMPTY_BOARD, type BoardState } from "../lib/missionBoard";

export type BoardConnection = "connecting" | "live" | "reconnecting";

/**
 * The Mission Control board, kept current by one multiplexed SSE stream
 * (`GET /api/mission-control/events`) instead of one stream per session. Every (re)connection
 * starts with a full snapshot, so nothing missed while disconnected stays stale.
 */
export function useMissionBoard(enabled: boolean): { board: BoardState; connection: BoardConnection; loaded: boolean } {
  const [board, dispatch] = useReducer(applyBoardEvent, EMPTY_BOARD);
  const [connection, setConnection] = useState<BoardConnection>("connecting");
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    if (!enabled) return;
    const es = new EventSource(missionControl.eventsUrl());
    es.onmessage = (e) => {
      let ev: BoardEvent;
      try {
        ev = JSON.parse(e.data) as BoardEvent;
      } catch {
        return;
      }
      if (ev.kind === "snapshot") {
        setLoaded(true);
        setConnection("live");
      }
      dispatch(ev);
    };
    es.onopen = () => setConnection("live");
    // EventSource reconnects by itself; the server answers with a fresh snapshot.
    es.onerror = () => setConnection("reconnecting");
    return () => es.close();
  }, [enabled]);

  return { board, connection, loaded };
}
