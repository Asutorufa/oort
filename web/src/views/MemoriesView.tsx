import { AnimatePresence } from "motion/react";
import { useEffect, useMemo, useState, type KeyboardEvent } from "react";
import { errorText, memories, projects as projectsApi } from "../api";
import type { Memory } from "../api/types";
import { ArrowLeftIcon, CopyIcon, FolderIcon, GlobeIcon, MemoryIcon, SearchIcon, TrashIcon, XIcon } from "../brand/Icons";
import { ConfirmModal, ErrorBar } from "../components/common";
import { Field } from "../components/forms";
import { AddButton, EmptyState, HeaderActions, useAutoSelect } from "../components/settings/MasterDetail";
import { SegmentedControl, Select } from "../components/ui";
import { navigate } from "../hooks/useHashRoute";
import { useFadeOnChange } from "../hooks/useFadeOnChange";
import { useResource } from "../hooks/useResource";
import { useI18n } from "../i18n";
import "../styles/memories.css";

interface Form {
  title: string;
  content: string;
  tags: string[];
  scope: string;
}

type ScopeFilter = "all" | "global" | "project";

const blank: Form = { title: "", content: "", tags: [], scope: "global" };
const toForm = (m: Memory): Form => ({ title: m.title, content: m.content, tags: m.tags, scope: m.scope });
const sameForm = (a: Form, b: Form) =>
  a.title === b.title &&
  a.content === b.content &&
  a.scope === b.scope &&
  a.tags.length === b.tags.length &&
  a.tags.every((tag, i) => tag === b.tags[i]);

/** What the agent (or you) saved across conversations: full-text search, edit, delete. */
export function MemoriesView({ selected }: { selected: string | null }) {
  const detailRef = useFadeOnChange<HTMLElement>(selected);
  const [query, setQuery] = useState("");
  const [scopeFilter, setScopeFilter] = useState<ScopeFilter>("all");
  const { t, fmt } = useI18n();
  const [debounced, setDebounced] = useState("");
  useEffect(() => {
    const timer = window.setTimeout(() => setDebounced(query), 220);
    return () => window.clearTimeout(timer);
  }, [query]);
  const list = useResource(() => memories.search(debounced), undefined);
  const projectList = useResource(() => projectsApi.list(), undefined);
  const reload = list.reload;
  useEffect(() => {
    reload();
  }, [debounced, reload]);
  const current = list.data?.find((m) => m.id === selected) ?? null;
  const isNew = selected === "new";
  const [form, setForm] = useState<Form>(blank);
  const [tagDraft, setTagDraft] = useState("");
  const [duplicateDraft, setDuplicateDraft] = useState<Form | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);

  const filtered = useMemo(() => {
    const items = list.data ?? [];
    if (scopeFilter === "global") return items.filter((m) => m.scope === "global");
    if (scopeFilter === "project") return items.filter((m) => m.scope !== "global");
    return items;
  }, [list.data, scopeFilter]);

  const scopeOptions = useMemo(() => {
    // Oort's projects (by name), plus any other scope a memory already uses.
    const projects = new Set<string>((projectList.data ?? []).map((p) => p.name));
    for (const m of list.data ?? []) {
      if (m.scope && m.scope !== "global") projects.add(m.scope);
    }
    if (form.scope && form.scope !== "global") projects.add(form.scope);
    return [
      { value: "global", label: t("mem.scopeGlobal"), icon: <GlobeIcon size={15} /> },
      ...[...projects].sort().map((s) => ({ value: s, label: s, icon: <FolderIcon size={15} /> })),
    ];
  }, [list.data, projectList.data, form.scope, t]);

  useEffect(() => {
    if (isNew && duplicateDraft) {
      setForm(duplicateDraft);
      setDuplicateDraft(null);
    } else {
      setForm(current ? toForm(current) : blank);
    }
    setTagDraft("");
    setError(null);
  }, [current?.id, current?.updated_at, isNew]); // eslint-disable-line react-hooks/exhaustive-deps

  useAutoSelect("memories", list.data, selected);

  const baseline = current ? toForm(current) : blank;
  const dirty = !sameForm(form, baseline) || tagDraft.trim().length > 0;
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));

  const addTag = (raw: string) => {
    const next = raw
      .split(",")
      .map((s) => s.trim())
      .filter((s) => s && !form.tags.includes(s));
    if (next.length > 0) set("tags", [...form.tags, ...next]);
    setTagDraft("");
  };

  const onTagKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter" || e.key === ",") {
      e.preventDefault();
      if (tagDraft.trim()) addTag(tagDraft);
    } else if (e.key === "Backspace" && !tagDraft && form.tags.length > 0) {
      set("tags", form.tags.slice(0, -1));
    }
  };

  const save = async () => {
    const pendingTags = tagDraft
      .split(",")
      .map((s) => s.trim())
      .filter((s) => s && !form.tags.includes(s));
    const tags = pendingTags.length > 0 ? [...form.tags, ...pendingTags] : form.tags;
    if (pendingTags.length > 0) {
      set("tags", tags);
      setTagDraft("");
    }
    try {
      const body = { title: form.title, content: form.content, tags, scope: form.scope || "global" };
      const saved = current ? await memories.update(current.id, body) : await memories.create(body);
      await list.reload();
      navigate("memories", saved.id);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const duplicate = () => {
    if (!current) return;
    setDuplicateDraft({
      ...toForm(current),
      title: `${current.title} (copy)`,
    });
    navigate("memories", "new");
  };

  const revert = () => {
    setForm(baseline);
    setTagDraft("");
    setError(null);
  };

  const remove = async () => {
    setConfirm(false);
    if (!current) return;
    try {
      await memories.remove(current.id);
      await list.reload();
      navigate("memories");
    } catch (e) {
      setError(errorText(e));
    }
  };

  if (list.data?.length === 0 && !query && !debounced && !isNew)
    return (
      <>
        <HeaderActions>
          <AddButton label={t("common.add")} onClick={() => navigate("memories", "new")} />
        </HeaderActions>
        <ErrorBar error={list.error} />
        <EmptyState icon={<MemoryIcon size={20} />} title={t("mem.empty")} action={{ label: t("common.add"), onClick: () => navigate("memories", "new") }}>
          {t("mem.intro")}
        </EmptyState>
      </>
    );

  const totalCount = list.data?.length ?? 0;

  return (
    <div className={`master-detail ${(current || isNew) ? "has-selection" : ""}`}>
      <HeaderActions>
        <AddButton label={t("common.add")} onClick={() => navigate("memories", "new")} />
      </HeaderActions>
      <aside className="pane left mem-list-pane">
        <div className="mem-search">
          <SearchIcon size={15} />
          <input type="search" placeholder={t("mem.search")} aria-label={t("mem.search")} value={query} onChange={(e) => setQuery(e.target.value)} />
        </div>
        <SegmentedControl<ScopeFilter>
          full
          size="sm"
          ariaLabel={t("mem.scope")}
          value={scopeFilter}
          onChange={setScopeFilter}
          options={[
            {
              value: "all",
              title: `${t("mem.filter.all")} (${totalCount})`,
              label: (
                <>
                  {t("mem.filter.all")}
                  <span className="mem-filter-count">{totalCount}</span>
                </>
              ),
            },
            { value: "global", label: t("mem.filter.global"), title: t("mem.filter.global") },
            { value: "project", label: t("mem.filter.project"), title: t("mem.filter.project") },
          ]}
        />
        <ErrorBar error={list.error} />
        <ul className="mem-items">
          {filtered.map((m) => (
            <li key={m.id}>
              <button type="button" className={`mem-item ${m.id === selected ? "selected" : ""}`} aria-current={m.id === selected || undefined} onClick={() => navigate("memories", m.id)}>
                <div className="mem-item-top">
                  <span className="mem-item-title">{m.title}</span>
                  <span className="mem-scope-badge">{m.scope}</span>
                </div>
                <span className="mem-item-sub">{m.content}</span>
              </button>
            </li>
          ))}
          {filtered.length === 0 && <li className="md-none">{t("mem.notFound")}</li>}
        </ul>
      </aside>
      <main ref={detailRef} className="pane detail mem-detail">
        {(current || isNew) && (
          <div className="mem-narrow-bar">
            <button type="button" className="md-back" onClick={() => navigate("memories")}>
              <ArrowLeftIcon size={14} />
              <span>{t("mem.allCount", { count: totalCount })}</span>
            </button>
            {current && (
              <button type="button" className="btn small" onClick={duplicate}>
                <CopyIcon size={13} />
                <span>{t("mem.duplicate")}</span>
              </button>
            )}
          </div>
        )}
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        {current || isNew ? (
          <div className="form mem-form">
            <div className="mem-head">
              <div className="mem-head-copy">
                <div className="mem-head-title">
                  <h2>{isNew ? t("mem.new") : current?.title}</h2>
                  {(current || form.scope) && <span className="mem-head-scope">{form.scope || "global"}</span>}
                </div>
                {current && <div className="muted">{t("mem.updated", { when: fmt.date(current.updated_at) })}</div>}
              </div>
              {current && (
                <button type="button" className="btn mem-dup-desktop" onClick={duplicate}>
                  <CopyIcon size={14} />
                  <span>{t("mem.duplicate")}</span>
                </button>
              )}
            </div>

            <section className="mem-card">
              <div className="mem-card-head">
                <h3>{t("mem.section.content")}</h3>
                <p>{t("mem.section.contentSub")}</p>
              </div>
              <Field label={t("mem.fieldTitle")}>
                <input value={form.title} onChange={(e) => set("title", e.target.value)} />
              </Field>
              <Field label={t("mem.content")} hint={t("mem.contentHint")}>
                <textarea rows={6} value={form.content} onChange={(e) => set("content", e.target.value)} />
              </Field>
            </section>

            <section className="mem-card">
              <div className="mem-card-head">
                <h3>{t("mem.section.scope")}</h3>
                <p>{t("mem.section.scopeSub")}</p>
              </div>
              <div className="mem-scope-grid">
                <Field label={t("mem.scope")} hint={t("mem.scopeHint")}>
                  <Select
                    value={form.scope || "global"}
                    options={scopeOptions}
                    onChange={(v) => set("scope", v)}
                    ariaLabel={t("mem.scope")}
                  />
                </Field>
                <Field label={t("mem.tags")} hint={t("mem.tagHint")}>
                  <div className="mem-tags-box">
                    {form.tags.map((tag) => (
                      <span key={tag} className="mem-tag">
                        <span>{tag}</span>
                        <button
                          type="button"
                          className="mem-tag-rm"
                          aria-label={`${t("common.delete")} ${tag}`}
                          onClick={() => set("tags", form.tags.filter((x) => x !== tag))}
                        >
                          <XIcon size={12} />
                        </button>
                      </span>
                    ))}
                    <input
                      value={tagDraft}
                      placeholder={t("mem.tagPlaceholder")}
                      aria-label={t("mem.tags")}
                      onChange={(e) => setTagDraft(e.target.value)}
                      onKeyDown={onTagKeyDown}
                      onBlur={() => tagDraft.trim() && addTag(tagDraft)}
                    />
                  </div>
                </Field>
              </div>
            </section>

            {current && (
              <section className="mem-danger-card">
                <div>
                  <h3>{t("mem.section.delete")}</h3>
                  <p>{t("mem.section.deleteSub")}</p>
                </div>
                <button type="button" className="btn danger-outline" onClick={() => setConfirm(true)}>
                  <TrashIcon size={14} />
                  <span>{t("common.delete")}</span>
                </button>
              </section>
            )}

            <div className="mem-foot">
              <button type="button" className="btn ghost" disabled={!dirty} onClick={revert}>
                {t("mem.revert")}
              </button>
              <button type="button" className="btn primary" onClick={save}>
                {current ? t("mem.save") : t("common.add")}
              </button>
            </div>
          </div>
        ) : null}
      </main>
      <AnimatePresence>
        {confirm && current && (
          <ConfirmModal
            key="confirm"
            title={t("mem.deleteTitle")}
            body={<p>{t("mem.deleteBody", { title: current.title })}</p>}
            cancelLabel={t("common.keep")}
            confirmLabel={t("common.deleteConfirm")}
            onConfirm={remove}
            onClose={() => setConfirm(false)}
          />
        )}
      </AnimatePresence>
    </div>
  );
}
