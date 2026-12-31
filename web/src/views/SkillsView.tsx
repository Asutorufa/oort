import { AnimatePresence } from "motion/react";
import { useEffect, useState } from "react";
import { errorText, skills } from "../api";
import type { Skill, SkillInput, SkillsReload } from "../api/types";
import { Markdown } from "../components/chat/LazyMarkdown";
import { ConfirmModal, ErrorBar } from "../components/common";
import { Field, FormSection, Toggle } from "../components/forms";
import { SegmentedControl } from "../components/ui";
import { AddMenu } from "../components/settings/AddMenu";
import { EmptyState, HeaderActions, MasterList, SplitView, useAutoSelect, useCollapsedList } from "../components/settings/MasterDetail";
import { onImported, openShare } from "../components/share/events";
import { ShareBundleButton } from "../components/share/ShareButtons";
import { navigate } from "../hooks/useHashRoute";
import { useResource } from "../hooks/useResource";
import { useResetOn } from "../hooks/useResetOn";
import { useT } from "../i18n";
import { MemoryIcon, RefreshIcon, SparkIcon, ToolIcon } from "../brand/Icons";
import { McpSkillsPanel } from "./McpSkillsPanel";
import { SkillHistory, SkillSuggestToggle } from "./SkillHistory";

interface Form {
  name: string;
  description: string;
  body: string;
  allowed_tools: string;
  tags: string;
  user_invocable: boolean;
  argument_hint: string;
  execution_mode: "inline" | "subagent";
  subagent_profile: string;
}

const blank: Form = {
  name: "",
  description: "",
  body: "",
  allowed_tools: "",
  tags: "",
  user_invocable: true,
  argument_hint: "",
  execution_mode: "inline",
  subagent_profile: "",
};
const toForm = (k: Skill): Form => ({
  name: k.name,
  description: k.description,
  body: k.body,
  allowed_tools: k.allowed_tools.join(", "),
  tags: k.tags.join(", "),
  user_invocable: k.user_invocable,
  argument_hint: k.argument_hint ?? "",
  execution_mode: k.execution_mode,
  subagent_profile: k.subagent_profile ?? "",
});
const list = (s: string) =>
  s
    .split(",")
    .map((x) => x.trim())
    .filter(Boolean);
const toInput = (f: Form): SkillInput => ({ ...f, allowed_tools: list(f.allowed_tools), tags: list(f.tags) });

/** SKILL.md files (read-only here) and skills created in the app, with preview and editor. */
export function SkillsView({ selected }: { selected: string | null }) {
  const all = useResource(skills.list);
  const [query, setQuery] = useState("");
  const [form, setForm] = useState<Form>(blank);
  const t = useT();
  const [tab, setTab] = useState<"preview" | "edit" | "history">("preview");
  const [error, setError] = useState<string | null>(null);
  const [reload, setReload] = useState<SkillsReload | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [copyFrom, setCopyFrom] = useState<Form | null>(null);
  const current = all.data?.find((k) => k.id === selected) ?? null;
  const isNew = selected === "new";

  useResetOn([current?.id, current?.updated_at, isNew], (last) => {
    setForm(current ? toForm(current) : (copyFrom ?? { ...blank, body: t("skills.bodyTemplate").replace(/\\n/g, "\n") }));
    setCopyFrom(null);
    // Restoring a version reloads the skill: its history stays open.
    setTab((tab) => (isNew ? "edit" : tab === "history" && current?.id === last?.[0] ? tab : "preview"));
    setError(null);
  });

  useAutoSelect("skills", all.data, selected);
  const { reload: reloadAll } = all;
  useEffect(() => onImported(reloadAll), [reloadAll]);

  const collapsed = useCollapsedList();
  // The picker has a search field of its own.
  const q = collapsed ? "" : query.trim().toLowerCase();
  const shown = (all.data ?? []).filter((k) => !q || `${k.name} ${k.description} ${k.tags.join(" ")}`.toLowerCase().includes(q));
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));

  const save = async () => {
    try {
      const saved = current?.editable ? await skills.update(current.id, toInput(form)) : await skills.create(toInput(form));
      await all.reload();
      navigate("skills", saved.id);
    } catch (e) {
      setError(errorText(e));
    }
  };
  const rescan = async () => {
    try {
      setReload(await skills.reload());
      await all.reload();
    } catch (e) {
      setError(errorText(e));
    }
  };
  const remove = async () => {
    setConfirm(false);
    if (!current) return;
    try {
      await skills.remove(current.id);
      await all.reload();
      navigate("skills");
    } catch (e) {
      setError(errorText(e));
    }
  };
  /** A file skill becomes an editable copy in the database (same name shadows the file). */
  const copyToDb = () => {
    if (!current) return;
    setCopyFrom(toForm(current));
    navigate("skills", "new");
  };

  const editable = isNew || !!current?.editable;

  const addGroups = [
    [
      { id: "new", label: t("skills.newTitle"), onPick: () => navigate("skills", "new") },
      { id: "import", label: t("share.import.title"), onPick: () => openShare({ type: "import" }) },
    ],
  ];

  if (all.data?.length === 0 && !isNew)
    return (
      <>
        <HeaderActions
          more={
            <button type="button" className="head-action" onClick={rescan} title={t("skills.rescanHint")}>
              <RefreshIcon size={14} />
              {t("skills.reload")}
            </button>
          }
        >
          <AddMenu label={t("common.add")} groups={addGroups} />
        </HeaderActions>
        <ErrorBar error={all.error} />
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        {reload && <div className="reload-note">{t("skills.loaded", { count: reload.file_skills })}{reload.warnings.map((w) => <div key={w} className="warn-text">{w}</div>)}</div>}
        <EmptyState icon={<SparkIcon size={20} />} title={t("skills.none")} menu={<AddMenu plain label={t("common.add")} groups={addGroups} />}>
          {t("skills.intro")} <code>~/.oort/skills/&lt;name&gt;/SKILL.md</code> {t("skills.introAfter")}
        </EmptyState>
        <SkillSuggestToggle />
        <McpSkillsPanel onChanged={() => void all.reload()} />
      </>
    );

  return (
    <>
      <HeaderActions
        more={
          <button type="button" className="head-action" onClick={rescan} title={t("skills.rescanHint")}>
            <RefreshIcon size={14} />
            {t("skills.reload")}
          </button>
        }
      >
        <AddMenu label={t("common.add")} groups={addGroups} />
      </HeaderActions>
      <SplitView
        list={
          <>
            {!collapsed && <input className="filter" placeholder={t("skills.search")} value={query} onChange={(e) => setQuery(e.target.value)} />}
            {reload && (
              <div className="reload-note">
                {t("skills.loaded", { count: reload.file_skills })}
                {reload.warnings.map((w) => (
                  <div key={w} className="warn-text">
                    {w}
                  </div>
                ))}
              </div>
            )}
            <ErrorBar error={all.error} />
            <MasterList
              label={t("nav.skills")}
              selected={selected}
              onSelect={(id) => navigate("skills", id)}
              empty={t("skills.none")}
              items={shown.map((k) => ({
                id: k.id,
                icon: k.source.kind !== "db" ? <MemoryIcon size={15} /> : <SparkIcon size={15} />,
                iconTitle: k.source.kind === "db" ? t("skills.app") : k.source.kind === "mcp" ? `MCP · ${k.source.server}` : "SKILL.md",
                title: `/${k.name}`,
                tag: k.source.kind === "db" ? undefined : k.source.kind === "mcp" ? "MCP" : "SKILL.md",
                sub: k.execution_mode === "subagent" ? `Subagent · ${k.description}` : k.description,
                keywords: k.tags.join(" "),
              }))}
            />
            <SkillSuggestToggle />
            <McpSkillsPanel onChanged={() => void all.reload()} />
          </>
        }
      >
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        {current || isNew ? (
          <div className="form wide">
            <div className="row">
              <h2>{isNew ? t("skills.newTitle") : `/${current?.name}`}</h2>
              <span className="spacer" />
              {current?.source.kind === "db" && <ShareBundleButton kind="prompt_template" id={current.id} name={current.name} />}
              <SegmentedControl
                size="sm"
                ariaLabel={t("skills.view")}
                value={tab}
                onChange={(v) => setTab(v)}
                options={[
                  { value: "preview", label: t("skills.preview") },
                  { value: "edit", label: editable ? t("skills.edit") : t("skills.source") },
                  ...(current?.source.kind === "db" ? [{ value: "history" as const, label: t("skills.history") }] : []),
                ]}
              />
            </div>
            {current?.source.kind === "mcp" && <div className="note">{t("mcpSkills.note", { server: current.source.server })}</div>}
            {current && (current.source.kind === "file" || current.source.kind === "plugin") && (
              <div className="note">
                {t("skills.fileNoteBefore")}
                <code>{current.source.path}</code>
                {t("skills.fileNoteMid")}{" "}
                <button className="text-btn" onClick={copyToDb}>
                  {t("skills.copyToApp")}
                </button>
                {t("skills.fileNoteAfter")}
              </div>
            )}
            {tab === "history" && current ? (
              <SkillHistory key={current.id} id={current.id} onRestored={all.reload} />
            ) : tab === "preview" ? (
              <div className="skill-preview">
                <p className="lead">{form.description}</p>
                {(form.tags || form.allowed_tools) && (
                  <div className="row">
                    {list(form.tags).map((x) => (
                      <span key={x} className="chip">
                        #{x}
                      </span>
                    ))}
                    {list(form.allowed_tools).map((x) => (
                      <span key={x} className="chip mono">
                        <ToolIcon size={11} /> {x}
                      </span>
                    ))}
                  </div>
                )}
                <Markdown text={form.body || t("skills.noBody")} />
              </div>
            ) : (
              <>
                <FormSection title={t("form.basics")}>
                  <div className="grid2">
                    <Field label={t("skills.name")} hint={t("skills.nameHint")}>
                      <input className="mono" value={form.name} disabled={!editable} onChange={(e) => set("name", e.target.value)} />
                    </Field>
                    <Field label={t("skills.tags")} hint={t("skills.tagsHint")}>
                      <input value={form.tags} disabled={!editable} onChange={(e) => set("tags", e.target.value)} />
                    </Field>
                  </div>
                  <Field label={t("skills.description")} hint={t("skills.descriptionHint")}>
                    <input value={form.description} disabled={!editable} onChange={(e) => set("description", e.target.value)} />
                  </Field>
                </FormSection>
                <FormSection title={t("form.behavior")}>
                  <div className="grid2">
                    <Field label={t("skills.invocation")} hint={t("skills.invocationHint")}>
                      <Toggle checked={form.user_invocable} onChange={(v) => editable && set("user_invocable", v)} label={t("skills.showAsCommand")} />
                    </Field>
                    <Field label={t("skills.argHint")} hint={t("skills.argHintHint")}>
                      <input className="mono" value={form.argument_hint} disabled={!editable} placeholder="<target>" onChange={(e) => set("argument_hint", e.target.value)} />
                    </Field>
                  </div>
                  <div className="grid2">
                    <Field label={t("skills.execMode")} hint={t("skills.execModeHint")}>
                      <SegmentedControl
                        ariaLabel={t("skills.execMode")}
                        disabled={!editable}
                        value={form.execution_mode}
                        onChange={(v) => set("execution_mode", v)}
                        options={[
                          { value: "inline", label: t("skills.inline"), title: t("skills.inlineHint") },
                          { value: "subagent", label: t("skills.subagent"), title: t("skills.subagentHint") },
                        ]}
                      />
                    </Field>
                    {form.execution_mode === "subagent" && (
                      <Field label={t("skills.profile")} hint={t("skills.profileHint")}>
                        <input
                          className="mono"
                          list="subagent-profiles"
                          value={form.subagent_profile}
                          disabled={!editable}
                          placeholder="explorer"
                          onChange={(e) => set("subagent_profile", e.target.value)}
                        />
                        <datalist id="subagent-profiles">
                          <option value="explorer">{t("subagent.explorer")}</option>
                          <option value="researcher">{t("subagent.researcher")}</option>
                          <option value="reviewer">{t("subagent.reviewer")}</option>
                        </datalist>
                      </Field>
                    )}
                  </div>
                  <Field label={t("skills.tools")} hint={t("skills.toolsHint")}>
                    <input className="mono" value={form.allowed_tools} disabled={!editable} onChange={(e) => set("allowed_tools", e.target.value)} />
                  </Field>
                </FormSection>
                <FormSection title={t("skills.body")}>
                  <textarea className="mono" rows={16} aria-label={t("skills.body")} value={form.body} disabled={!editable} onChange={(e) => set("body", e.target.value)} />
                </FormSection>
                {editable && (
                  <div className="row actions">
                    <button className="btn primary" onClick={save}>
                      {isNew ? t("common.create") : t("skills.save")}
                    </button>
                    <span className="spacer" />
                    {current && (
                      <button className="btn danger-outline" onClick={() => setConfirm(true)}>
                        {t("common.delete")}
                      </button>
                    )}
                  </div>
                )}
              </>
            )}
          </div>
        ) : (
          null
        )}
      </SplitView>
      <AnimatePresence>
        {confirm && current && (
          <ConfirmModal
            key="confirm"
            title={t("skills.deleteTitle")}
            body={<p>{t("skills.deleteBody", { name: current.name })}</p>}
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
