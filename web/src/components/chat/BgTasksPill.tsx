import { motion } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { sessions } from "../../api";
import type { BgTaskRead, BgTaskSummary } from "../../api/types";
import { ChevronDown, RefreshIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { spring } from "../../lib/motion";
import { Popover } from "../ui";

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

/**
 * Header pill for background shell tasks started in this session (`run_command(background: true)`).
 * Hidden until at least one background task exists in the session.
 */
export function BgTasksPill({
  sessionId,
  enabled,
  refreshKey,
  open: controlledOpen,
  onOpenChange,
  onTaskCountChange,
  hideTrigger = false,
}: {
  sessionId: string;
  enabled: boolean;
  refreshKey: number;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  onTaskCountChange?: (count: number) => void;
  hideTrigger?: boolean;
}) {
  const t = useT();
  const [internalOpen, setInternalOpen] = useState(false);
  const open = controlledOpen ?? internalOpen;
  // Depends on whether the caller controls it, not on the value: an identity that changed on
  // every open would rerun the session reset below and close the panel at once.
  const controlled = controlledOpen !== undefined;
  const setOpen = useCallback(
    (next: boolean) => {
      if (!controlled) setInternalOpen(next);
      onOpenChange?.(next);
    },
    [controlled, onOpenChange],
  );

  const [tasks, setTasks] = useState<BgTaskSummary[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [log, setLog] = useState<BgTaskRead | null>(null);
  const [stopping, setStopping] = useState<string | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const logRef = useRef<HTMLPreElement>(null);

  const loadTasks = useCallback(async () => {
    if (!enabled) {
      setTasks([]);
      return;
    }
    try {
      const res = await sessions.bgTasks(sessionId);
      setTasks(res.tasks);
    } catch {
      // Quietly ignore transient polling errors
    }
  }, [sessionId, enabled]);

  useEffect(() => {
    onTaskCountChange?.(tasks.length);
  }, [tasks.length, onTaskCountChange]);

  useEffect(() => {
    setTasks([]);
    setSelectedId(null);
    setLog(null);
    setOpen(false);
  }, [sessionId, setOpen]);

  useEffect(() => {
    void loadTasks();
  }, [loadTasks, refreshKey]);

  const runningCount = tasks.filter((x) => x.status === "running").length;

  // Poll while popover is open or any task is running
  useEffect(() => {
    if (!enabled || (!open && runningCount === 0)) return;
    const id = window.setInterval(() => {
      void loadTasks();
    }, open ? 2000 : 4000);
    return () => window.clearInterval(id);
  }, [enabled, open, runningCount, loadTasks]);

  // Auto-select first task when opened
  useEffect(() => {
    if (!open || tasks.length === 0) return;
    if (!selectedId || !tasks.some((x) => x.task_id === selectedId)) {
      setSelectedId(tasks[0].task_id);
    }
  }, [open, tasks, selectedId]);

  const loadOutput = useCallback(async (taskId: string) => {
    try {
      const res = await sessions.bgTaskOutput(sessionId, taskId, 0, 65536);
      setLog(res);
    } catch {
      setLog(null);
    }
  }, [sessionId]);

  useEffect(() => {
    if (!open || !selectedId) return;
    void loadOutput(selectedId);
    const current = tasks.find((x) => x.task_id === selectedId);
    if (current?.status !== "running") return;
    const id = window.setInterval(() => {
      void loadOutput(selectedId);
    }, 1500);
    return () => window.clearInterval(id);
  }, [open, selectedId, tasks, loadOutput]);

  useLayoutEffect(() => {
    const el = logRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [log?.output]);

  const handleStop = async (taskId: string) => {
    setStopping(taskId);
    try {
      await sessions.stopBgTask(sessionId, taskId);
      await loadTasks();
      if (selectedId === taskId) await loadOutput(taskId);
    } finally {
      setStopping(null);
    }
  };

  if (!enabled || tasks.length === 0) return null;

  const statusLabel = (s: string) => {
    if (s === "running") return t("obs.bgStatus.running");
    if (s === "stopped") return t("obs.bgStatus.stopped");
    return t("obs.bgStatus.exited");
  };

  return (
    <>
      {!hideTrigger && (
        <button
          ref={trigger}
        type="button"
        className={`btn ghost nowrap ${open ? "on" : ""}`}
        onClick={() => setOpen(!open)}
        aria-expanded={open}
        aria-haspopup="dialog"
        title={t("obs.bgTasksTitle")}
      >
        <span className={`obs-dot ${runningCount > 0 ? "running" : ""}`} />
        <span>{t("obs.bgTasks")}</span>
        <span className="obs-pill-count">{runningCount > 0 ? runningCount : tasks.length}</span>
        <ChevronDown size={13} />
        </button>
      )}

      <Popover anchor={trigger} open={open} onClose={() => setOpen(false)} placement="bottom" align="end" className="bgt-pop" role="dialog">
        <div className="bgt-head">
          <span className="bgt-title">
            {t("obs.bgTasksTitle")}
            {runningCount > 0 && <span className="muted"> · {t("obs.bgTasksRunning", { count: runningCount })}</span>}
          </span>
          <button type="button" className="btn ghost small" onClick={() => { void loadTasks(); if (selectedId) void loadOutput(selectedId); }}>
            <RefreshIcon size={12} />
            {t("obs.refresh")}
          </button>
        </div>

        <motion.ul className="bgt-list" layoutScroll>
          {tasks.map((task) => (
            <li
              key={task.task_id}
              className={`bgt-row ${selectedId === task.task_id ? "selected" : ""}`}
              onClick={() => setSelectedId(task.task_id)}
            >
              {selectedId === task.task_id && <motion.span layoutId="bgt-row-active" className="nav-highlight" transition={spring} />}
              <div className="bgt-main">
                <span className="bgt-cmd" title={task.command}>{task.command}</span>
                <div className="bgt-meta">
                  <span className="mono">{task.task_id}</span>
                  <span className={`bgt-badge ${task.status}`}>{statusLabel(task.status)}</span>
                  {task.exit_code != null && <span>{t("obs.bgExitCode", { code: task.exit_code })}</span>}
                  <span>{formatBytes(task.output_bytes)}</span>
                </div>
              </div>
              {task.status === "running" && (
                <button
                  type="button"
                  className="btn danger-outline small"
                  disabled={stopping === task.task_id}
                  onClick={(e) => {
                    e.stopPropagation();
                    void handleStop(task.task_id);
                  }}
                >
                  {stopping === task.task_id ? t("obs.bgStopping") : t("obs.bgStop")}
                </button>
              )}
            </li>
          ))}
        </motion.ul>

        {selectedId && (
          <div className="bgt-log-wrap">
            <div className="bgt-log-head">
              <span>{t("obs.bgOutput")} · <span className="mono">{selectedId}</span></span>
              {log?.truncated_before_offset && <span>{t("obs.bgTruncated")}</span>}
            </div>
            <pre ref={logRef} className="bgt-log">
              {log?.output ? log.output : t("obs.bgNoOutput")}
            </pre>
          </div>
        )}
      </Popover>
    </>
  );
}
