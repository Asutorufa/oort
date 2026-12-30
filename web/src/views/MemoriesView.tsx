import { AnimatePresence } from "motion/react";
import { useEffect, useMemo, useState, type KeyboardEvent } from "react";
import { errorText, memories, presets as presetsApi, projects as projectsApi } from "../api";
import type { Memory } from "../api/types";
import { ChatBubbleIcon, CopyIcon, FolderIcon, GlobeIcon, LockIcon, MemoryIcon, SearchIcon, TrashIcon, XIcon } from "../brand/Icons";
import { ConfirmModal, ErrorBar } from "../components/common";
import { Field } from "../components/forms";
import { AddButton, EmptyState, HeaderActions, SplitView, useAutoSelect, useCollapsedList } from "../components/settings/MasterDetail";
import { EntityPicker, Fold, Select, Switch } from "../components/ui";
import { href, navigate } from "../hooks/useHashRoute";
import { useResource } from "../hooks/useResource";
import { useResetOn } from "../hooks/useResetOn";
import { useI18n } from "../i18n";
import { sortBots, botName } from "../lib/bots";
import { MEMORY_CATEGORIES, visibilityFor, type Category } from "../lib/memories";
import { CategoryFilter, MemoryRow, VisibilityCard, categoryLabel } from "./memories/MemoryParts";
import "../styles/memories.css";

interface Form {
  title: string;
  content: string;
  tags: string[];
  scope: string;
  category: Category;
  enabled: boolean;
  /** Shared with every assistant (else only `bots`). */
  everyone: boolean;
  bots: string[];
}

const blank: Form = { title: "", content: "", tags: [], scope: "global", category: "general", enabled: true, everyone: true, bots: [] };
const toForm = (m: Memory): Form => ({
  title: m.title,
  content: m.content,
  tags: m.tags,
  scope: m.scope,
  category: m.category ?? "general",
  enabled: m.enabled ?? true,
  everyone: (m.scope_type ?? "global") === "global",
  bots: m.allowed_bot_ids ?? [],
});
const sameList = (a: string[], b: string[]) => a.length === b.length && a.every((x, i) => x === b[i]);
const sameForm = (a: Form, b: Form) =>
  a.title === b.title &&
  a.content === b.content &&
  a.scope === b.scope &&
  a.category === b.category &&
  a.enabled === b.enabled &&
  a.everyone === b.everyone &&
  sameList(a.bots, b.bots) &&
  sameList(a.tags, b.tags);

/**
 * The Memory Notebook (#257): everything the assistants (or you) saved across conversations.
 * Filter by category or bot, full-text search, edit, switch off, choose which bots see it.
 */
export function MemoriesView({ selected }: { selected: string | null }) {
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<Category | "">("");
  const [botFilter, setBotFilter] = useState("");
  const { t, fmt } = useI18n();
  const collapsed = useCollapsedList();
  const [debounced, setDebounced] = useState("");
  useEffect(() => {
    const timer = window.setTimeout(() => setDebounced(query), 220);
    return () => window.clearTimeout(timer);
  }, [query]);
  // The picker searches by itself: what was typed for the list must not narrow it unseen.
  useEffect(() => {
    if (!collapsed) return;
    setQuery("");
    setDebounced("");
  }, [collapsed]);
  const list = useResource(() => memories.search(debounced, { bot: botFilter }), undefined);
  const projectList = useResource(() => projectsApi.list(), undefined);
  const presetList = useResource(() => presetsApi.list(), undefined);
  const bots = useMemo(() => sortBots(presetList.data ?? []), [presetList.data]);
  const reload = list.reload;
  useEffect(() => {
    reload();
  }, [debounced, botFilter, reload]);
  const current = list.data?.find((m) => m.id === selected) ?? null;
  const isNew = selected === "new";
  const [form, setForm] = useState<Form>(blank);
  const [tagDraft, setTagDraft] = useState("");
  const [duplicateDraft, setDuplicateDraft] = useState<Form | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);

  const counts = useMemo(() => {
    const out = new Map<string, number>();
    for (const m of list.data ?? []) out.set(m.category ?? "general", (out.get(m.category ?? "general") ?? 0) + 1);
    return out;
  }, [list.data]);
  const filtered = useMemo(() => (list.data ?? []).filter((m) => !category || (m.category ?? "general") === category), [list.data, category]);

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

  useResetOn([current?.id, current?.updated_at, isNew], () => {
    if (isNew && duplicateDraft) {
      setForm(duplicateDraft);
      setDuplicateDraft(null);
    } else {
      setForm(current ? toForm(current) : blank);
    }
    setTagDraft("");
    setError(null);
  });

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
      const body = {
        title: form.title,
        content: form.content,
        tags,
        scope: form.scope || "global",
        category: form.category,
        enabled: form.enabled,
        ...visibilityFor(form.everyone, form.bots, bots.map((b) => b.id)),
      };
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

  if (list.data?.length === 0 && !query && !debounced && !botFilter && !isNew)
    return (
      <>
        <HeaderActions>
          <AddButton label={t("memnb.addNote")} onClick={() => navigate("memories", "new")} />
        </HeaderActions>
        <ErrorBar error={list.error} />
        <EmptyState icon={<MemoryIcon size={20} />} title={t("mem.empty")} action={{ label: t("memnb.addNote"), onClick: () => navigate("memories", "new") }}>
          {t("memnb.intro")}
        </EmptyState>
      </>
    );

  const byCategory = MEMORY_CATEGORIES.flatMap((c) =>
    (list.data ?? [])
      .filter((m) => (m.category ?? "general") === c)
      .map((m) => ({
        value: m.id,
        label: m.title,
        keywords: m.content,
        tag: m.scope_type !== "global" ? t("memnb.private") : undefined,
        state: m.enabled ? undefined : t("memnb.off"),
        group: t(categoryLabel(c)),
      })),
  );
  const categoryOptions = MEMORY_CATEGORIES.map((c) => ({ value: c, label: t(categoryLabel(c)) }));
  const botOptions = [{ value: "", label: t("memnb.visibleToAll") }, ...bots.map((b) => ({ value: b.id, label: botName(b) }))];

  return (
    <>
      <HeaderActions>
        <AddButton label={t("memnb.addNote")} onClick={() => navigate("memories", "new")} />
      </HeaderActions>
      <SplitView
        list={
          <div className="mem-list-pane">
            {!collapsed && (
              <>
                <div className="mem-search">
                  <SearchIcon size={15} />
                  <input type="search" placeholder={t("mem.search")} aria-label={t("mem.search")} value={query} onChange={(e) => setQuery(e.target.value)} />
                </div>
                <CategoryFilter value={category} counts={counts} onChange={setCategory} />
              </>
            )}
            {bots.length > 0 && (
              <Select value={botFilter} options={botOptions} onChange={setBotFilter} ariaLabel={t("memnb.visibleTo")} />
            )}
            <ErrorBar error={list.error} />
            {collapsed ? (
              <EntityPicker
                label={t("nav.memories")}
                value={selected}
                placeholder={isNew ? t("picker.newItem") : list.data?.length === 0 ? t("mem.notFound") : undefined}
                onPick={(id) => navigate("memories", id)}
                items={byCategory}
              />
            ) : (
              <div className="mem-items" role="list">
                <AnimatePresence initial={false}>
                  {filtered.map((m, i) => (
                    <Fold key={m.id} role="listitem" far={i >= 24}>
                      <MemoryRow m={m} selected={m.id === selected} onOpen={() => navigate("memories", m.id)} />
                    </Fold>
                  ))}
                  {list.data && filtered.length === 0 && (
                    <Fold key="none" role="listitem">
                      <p className="md-none">{t("mem.notFound")}</p>
                    </Fold>
                  )}
                </AnimatePresence>
              </div>
            )}
          </div>
        }
      >
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        {current || isNew ? (
          <div className="form mem-form">
            <div className="mem-head">
              <div className="mem-head-copy">
                <div className="mem-head-title">
                  <h2>{isNew ? t("mem.new") : current?.title}</h2>
                  {(current || form.scope) && <span className="mem-head-scope">{form.scope || "global"}</span>}
                </div>
                {current && (
                  <div className="mem-provenance muted">
                    <span>{t("mem.updated", { when: fmt.date(current.updated_at) })}</span>
                    {current.updated_by === "user" ? (
                      <span className="mem-author" title={t("memnb.byUserHint")}>
                        <LockIcon size={12} /> {t("memnb.byUser")}
                      </span>
                    ) : (
                      <span className="mem-author">{t("memnb.byAgent")}</span>
                    )}
                    {current.source_session_id && (
                      <a className="mem-source" href={href("chat", current.source_session_id)}>
                        <ChatBubbleIcon size={12} /> {t("memnb.fromChat")}
                      </a>
                    )}
                  </div>
                )}
              </div>
              {current && (
                <button type="button" className="btn mem-dup-btn" onClick={duplicate}>
                  <CopyIcon size={14} />
                  <span>{t("mem.duplicate")}</span>
                </button>
              )}
            </div>

            <section className="mem-card mem-switch-card">
              <Switch label={t("memnb.enabled")} description={t("memnb.enabledHint")} checked={form.enabled} onChange={(v) => set("enabled", v)} />
            </section>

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
                <Field label={t("memnb.category")}>
                  <Select value={form.category} options={categoryOptions} onChange={(v) => set("category", v)} ariaLabel={t("memnb.category")} />
                </Field>
                <Field label={t("mem.scope")} hint={t("mem.scopeHint")}>
                  <Select
                    value={form.scope || "global"}
                    options={scopeOptions}
                    onChange={(v) => set("scope", v)}
                    ariaLabel={t("mem.scope")}
                  />
                </Field>
                <Field label={t("mem.tags")} hint={t("mem.tagHint")}>
                  <div className="token-field" onClick={(e) => e.target === e.currentTarget && e.currentTarget.querySelector("input")?.focus()}>
                    {form.tags.map((tag) => (
                      <span key={tag} className="token">
                        <span className="token-text">{tag}</span>
                        <button
                          type="button"
                          className="token-x"
                          aria-label={`${t("common.delete")} ${tag}`}
                          onClick={() => set("tags", form.tags.filter((x) => x !== tag))}
                        >
                          <XIcon size={10} />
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

            <VisibilityCard
              bots={bots}
              everyone={form.everyone}
              picked={form.bots}
              onEveryone={(v) => set("everyone", v)}
              onPicked={(ids) => set("bots", ids)}
            />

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
                {current ? t("mem.save") : t("memnb.addNote")}
              </button>
            </div>
          </div>
        ) : null}
      </SplitView>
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
    </>
  );
}
