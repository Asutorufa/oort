import { Fragment, useMemo, useState } from "react";
import { CheckIcon, ChevronDown } from "../brand/Icons";
import { Checkbox } from "../components/ui";
import { useT } from "../i18n";
import type { WidgetProps } from "./protocol";
import { Done, WidgetCard } from "./WidgetCard";

interface Column {
  key: string;
  label: string;
}
interface RowAction {
  id: string;
  label: string;
}
type Row = Record<string, unknown>;

interface TablePayload {
  action?: string;
  row_index?: number;
  row_indices?: number[];
}

const show = (v: unknown) => (v == null ? "" : typeof v === "object" ? JSON.stringify(v) : String(v));

const showDetail = (v: unknown) => {
  if (v == null) return "";
  if (typeof v === "object") return JSON.stringify(v, null, 2);
  return String(v);
};

/** Filterable, sortable table with reusable row actions, optional multi-select batching, and inline details. */
export function DataTable({ id, spec, response, responses, actions, disabled, busy, onJumpToSeq }: WidgetProps) {
  const columns = useMemo(() => (spec.data.columns as Column[]) ?? [], [spec.data.columns]);
  const rows = useMemo(() => (spec.data.rows as Row[]) ?? [], [spec.data.rows]);
  const rowActions = useMemo(() => (spec.data.row_actions as RowAction[]) ?? [], [spec.data.row_actions]);
  const singleAction = spec.data.single_action === true;
  const multiSelect = spec.data.multi_select === true;
  const detailKey = typeof spec.data.detail_key === "string" && spec.data.detail_key.trim() ? spec.data.detail_key.trim() : null;

  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<{ key: string; dir: 1 | -1 } | null>(null);
  const [sending, setSending] = useState<string | null>(null);
  const [optimistic, setOptimistic] = useState<Array<{ baseLen: number; action: string; indices: number[] }>>([]);
  const [selected, setSelected] = useState<Set<number>>(() => new Set());
  const [expanded, setExpanded] = useState<Set<number>>(() => new Set());
  const t = useT();

  const persisted = useMemo(() => responses ?? (response ? [response] : []), [responses, response]);
  const activeOptimistic = useMemo(
    () => optimistic.filter((o) => o.baseLen >= persisted.length),
    [optimistic, persisted.length],
  );

  const { visitedActions, rowSeq, lastChoice, totalInteractions } = useMemo(() => {
    const visited = new Set<string>();
    const seqMap = new Map<number, number>();
    let latest: { action: string; rowIndex: number } | null = null;

    for (const r of persisted) {
      const p = (r.payload && typeof r.payload === "object" ? r.payload : {}) as TablePayload;
      const action = p.action ?? "";
      const indices = Array.isArray(p.row_indices)
        ? p.row_indices
        : typeof p.row_index === "number"
          ? [p.row_index]
          : [];
      for (const idx of indices) {
        if (action) visited.add(`${action}:${idx}`);
        seqMap.set(idx, r.seq);
        latest = { action, rowIndex: idx };
      }
    }
    for (const o of activeOptimistic) {
      for (const idx of o.indices) {
        visited.add(`${o.action}:${idx}`);
        latest = { action: o.action, rowIndex: idx };
      }
    }
    return {
      visitedActions: visited,
      rowSeq: seqMap,
      lastChoice: latest,
      totalInteractions: persisted.length + activeOptimistic.length,
    };
  }, [persisted, activeOptimistic]);

  const hasDetails = useMemo(
    () => !!detailKey && rows.some((r) => r[detailKey] != null && String(r[detailKey]).trim() !== ""),
    [detailKey, rows],
  );

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = rows
      .map((r, index) => ({ r, index }))
      .filter(
        ({ r }) =>
          !q ||
          columns.some((c) => show(r[c.key]).toLowerCase().includes(q)) ||
          (detailKey ? show(r[detailKey]).toLowerCase().includes(q) : false),
      );
    if (sort) {
      list.sort((a, b) => {
        const x = a.r[sort.key];
        const y = b.r[sort.key];
        const n = typeof x === "number" && typeof y === "number" ? x - y : show(x).localeCompare(show(y), undefined, { numeric: true });
        return n * sort.dir;
      });
    }
    return list;
  }, [rows, columns, detailKey, query, sort]);

  const lockedSingle = singleAction && totalInteractions > 0;
  const actionsBlocked = !!disabled || !!busy || sending !== null || lockedSingle;
  const showCheckboxes = multiSelect && rowActions.length > 0 && !lockedSingle;

  const actSingle = async (action: RowAction, row: Row, index: number) => {
    const key = `row:${action.id}:${index}`;
    const baseLen = persisted.length;
    setSending(key);
    try {
      await actions.respond(id, "data_table", {
        action: action.id,
        action_label: action.label,
        row_index: index,
        row,
      });
      setOptimistic((prev) => [...prev.filter((o) => o.baseLen >= baseLen), { baseLen, action: action.id, indices: [index] }]);
    } finally {
      setSending(null);
    }
  };

  const actBatch = async (action: RowAction) => {
    const indices = Array.from(selected).sort((a, b) => a - b);
    if (indices.length === 0) return;
    if (indices.length === 1) {
      const idx = indices[0];
      await actSingle(action, rows[idx], idx);
      setSelected(new Set());
      return;
    }
    const key = `batch:${action.id}`;
    const baseLen = persisted.length;
    setSending(key);
    try {
      await actions.respond(id, "data_table", {
        action: action.id,
        action_label: action.label,
        row_indices: indices,
        rows: indices.map((i) => rows[i]),
      });
      setOptimistic((prev) => [...prev.filter((o) => o.baseLen >= baseLen), { baseLen, action: action.id, indices }]);
      setSelected(new Set());
    } finally {
      setSending(null);
    }
  };

  const toggleRow = (index: number) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(index)) next.delete(index);
      else next.add(index);
      return next;
    });
  };

  const visibleIndices = shown.map((s) => s.index);
  const allVisibleSelected = visibleIndices.length > 0 && visibleIndices.every((idx) => selected.has(idx));
  const toggleAllVisible = () => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (allVisibleSelected) {
        for (const idx of visibleIndices) next.delete(idx);
      } else {
        for (const idx of visibleIndices) next.add(idx);
      }
      return next;
    });
  };

  const toggleExpand = (index: number) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(index)) next.delete(index);
      else next.add(index);
      return next;
    });
  };

  const colSpan = columns.length + (hasDetails ? 1 : 0) + (showCheckboxes ? 1 : 0) + (rowActions.length > 0 ? 1 : 0);

  const statusNode =
    lockedSingle && lastChoice ? (
      <Done>
        {t("widget.rowChosen", {
          action: rowActions.find((a) => a.id === lastChoice.action)?.label ?? lastChoice.action,
          row: lastChoice.rowIndex + 1,
        })}
      </Done>
    ) : totalInteractions > 0 ? (
      <Done>{t("widget.interactions", { count: totalInteractions })}</Done>
    ) : busy && rowActions.length > 0 ? (
      <span className="pill">{t("widget.waitingTurn")}</span>
    ) : undefined;

  return (
    <WidgetCard title={spec.title} kind="table" status={statusNode}>
      {rows.length > 5 && (
        <input className="table-filter" placeholder={t("widget.filter")} value={query} onChange={(e) => setQuery(e.target.value)} />
      )}
      <div className="table-wrap">
        <table className="data-table">
          <thead>
            <tr>
              {showCheckboxes && (
                <th className="col-check" scope="col">
                  <Checkbox checked={allVisibleSelected} onChange={toggleAllVisible} ariaLabel={t("widget.selectAll")} />
                </th>
              )}
              {hasDetails && <th className="col-expand" scope="col" />}
              {columns.map((c) => (
                <th key={c.key} onClick={() => setSort((s) => (s?.key === c.key ? { key: c.key, dir: s.dir === 1 ? -1 : 1 } : { key: c.key, dir: 1 }))}>
                  {c.label}
                  <span className="sort">{sort?.key === c.key ? (sort.dir === 1 ? "▲" : "▼") : ""}</span>
                </th>
              ))}
              {rowActions.length > 0 && <th />}
            </tr>
          </thead>
          <tbody>
            {shown.map(({ r, index }) => {
              const rowDetail = detailKey ? r[detailKey] : undefined;
              const rowHasDetail = hasDetails && rowDetail != null && String(rowDetail).trim() !== "";
              const isExpanded = rowHasDetail && expanded.has(index);
              const isChosen = lastChoice?.rowIndex === index;
              const seq = rowSeq.get(index);
              const isSelected = selected.has(index);
              const hasAnyVisited = rowActions.some((a) => visitedActions.has(`${a.id}:${index}`));
              return (
                <Fragment key={index}>
                  <tr className={`${isChosen ? "chosen" : hasAnyVisited ? "visited" : ""} ${isSelected ? "selected" : ""}`.trim()}>
                    {showCheckboxes && (
                      <td className="col-check">
                        <Checkbox checked={isSelected} onChange={() => toggleRow(index)} ariaLabel={t("widget.selectRow", { row: index + 1 })} />
                      </td>
                    )}
                    {hasDetails && (
                      <td className="col-expand">
                        {rowHasDetail && (
                          <button
                            type="button"
                            className={`btn ghost icon table-expand-btn ${isExpanded ? "open" : ""}`}
                            aria-expanded={isExpanded}
                            aria-label={isExpanded ? t("widget.collapseDetail") : t("widget.expandDetail")}
                            title={isExpanded ? t("widget.collapseDetail") : t("widget.expandDetail")}
                            onClick={() => toggleExpand(index)}
                          >
                            <ChevronDown size={13} />
                          </button>
                        )}
                      </td>
                    )}
                    {columns.map((c) => (
                      <td key={c.key}>{show(r[c.key])}</td>
                    ))}
                    {rowActions.length > 0 && (
                      <td className="row-actions">
                        {rowActions.map((a) => {
                          const isVisited = visitedActions.has(`${a.id}:${index}`);
                          const isSendingThis = sending === `row:${a.id}:${index}`;
                          return (
                            <button
                              key={a.id}
                              type="button"
                              className={`btn small ${isVisited ? "visited" : ""}`}
                              disabled={actionsBlocked}
                              title={busy && !lockedSingle ? t("widget.waitingTurn") : undefined}
                              onClick={() => void actSingle(a, r, index)}
                            >
                              {isVisited && !isSendingThis && <CheckIcon size={12} />}
                              {isSendingThis ? t("widget.sending") : a.label}
                            </button>
                          );
                        })}
                        {seq != null && onJumpToSeq && (
                          <button
                            type="button"
                            className="btn ghost small table-jump-btn"
                            title={t("widget.jumpToReply")}
                            aria-label={t("widget.jumpToReply")}
                            onClick={() => onJumpToSeq(seq)}
                          >
                            ↗
                          </button>
                        )}
                      </td>
                    )}
                  </tr>
                  {isExpanded && (
                    <tr className="table-detail-row">
                      <td colSpan={colSpan}>
                        <div className="table-detail-body">{showDetail(rowDetail)}</div>
                      </td>
                    </tr>
                  )}
                </Fragment>
              );
            })}
            {shown.length === 0 && (
              <tr>
                <td colSpan={colSpan} className="muted">
                  {t("widget.noRows")}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      {showCheckboxes && selected.size > 0 && (
        <div className="table-batch-bar">
          <span className="table-batch-count">{t("widget.selectedCount", { count: selected.size })}</span>
          <button type="button" className="btn ghost small" onClick={() => setSelected(new Set())}>
            {t("widget.clearSelection")}
          </button>
          <span className="spacer" />
          <div className="table-batch-actions">
            {rowActions.map((a) => {
              const isSendingThis = sending === `batch:${a.id}`;
              return (
                <button
                  key={a.id}
                  type="button"
                  className="btn primary small"
                  disabled={actionsBlocked}
                  onClick={() => void actBatch(a)}
                >
                  {isSendingThis ? t("widget.sending") : t("widget.batchAction", { action: a.label, count: selected.size })}
                </button>
              );
            })}
          </div>
        </div>
      )}
    </WidgetCard>
  );
}
