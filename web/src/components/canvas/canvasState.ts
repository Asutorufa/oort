// Per-session, per-canvas state saved by `window.oort.saveState` inside HTML canvases.

function stateStorageKey(sessionId: string, canvasId: string): string {
  return `oort.canvas.state:${sessionId}:${canvasId}`;
}

export function loadCanvasState(sessionId: string, canvasId: string): unknown {
  try {
    const raw = localStorage.getItem(stateStorageKey(sessionId, canvasId));
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

export function saveCanvasState(sessionId: string, canvasId: string, data: unknown): void {
  try {
    localStorage.setItem(stateStorageKey(sessionId, canvasId), JSON.stringify(data));
  } catch {
    // ignore quota errors
  }
}
