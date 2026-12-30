import { AnimatePresence } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { errorText, presets, projects, PROJECTS_CHANGED, providers } from "../api";
import type { CreateProjectRootInput, Project, ProjectRoot } from "../api/types";
import { FolderIcon, PlusIcon, ServerIcon, XIcon } from "../brand/Icons";
import { ConfirmModal, ErrorBar } from "../components/common";
import { useToast } from "../components/common/Toast";
import { Field } from "../components/forms";
import { AddButton, EmptyState, HeaderActions, ItemHighlight, SettingsLoading, useAutoSelect } from "../components/settings/MasterDetail";
import { ProjectInstructionsCard } from "../components/settings/ProjectInstructionsCard";
import { ProjectKnowledgeCard, useProjectDocCount } from "../components/settings/ProjectKnowledgeCard";
import { Checkbox, SegmentedControl, Select } from "../components/ui";
import { WorkspacePathPicker } from "../components/workspace/WorkspacePathPicker";
import { navigate } from "../hooks/useHashRoute";
import { machineHint, machineLabel, useMachines } from "../hooks/useMachines";
import { useResource } from "../hooks/useResource";
import { placeOfRoot, rootPlace, type Place } from "../lib/place";
import { useResetOn } from "../hooks/useResetOn";
import { useViewport } from "../hooks/useViewport";
import { useT } from "../i18n";
import { slidePane } from "../lib/paneSlide";

const DEFAULT_INSTRUCTION_FILES = ["AGENTS.md", "AGENTS.override.md", "CLAUDE.md"];

/** Sections of an existing project's settings (#109). */
type ProjectTab = "roots" | "knowledge" | "instructions";
const TABS: ProjectTab[] = ["roots", "knowledge", "instructions"];

interface ProjectForm {
  name: string;
  description: string;
  default_preset_id: string;
  default_provider_id: string;
  default_model: string;
  instructions: string;
  auto_load_instructions: boolean;
  instruction_files: string[];
  load_from_read_only_roots: boolean;
}

const blankForm: ProjectForm = {
  name: "",
  description: "",
  default_preset_id: "",
  default_provider_id: "",
  default_model: "",
  instructions: "",
  auto_load_instructions: true,
  instruction_files: DEFAULT_INSTRUCTION_FILES,
  load_from_read_only_roots: false,
};

const toForm = (p: Project): ProjectForm => ({
  name: p.name,
  description: p.description ?? "",
  default_preset_id: p.default_preset_id ?? "",
  default_provider_id: p.default_provider_id ?? "",
  default_model: p.default_model ?? "",
  instructions: p.instructions ?? "",
  auto_load_instructions: p.auto_load_instructions ?? true,
  instruction_files: p.instruction_files ?? DEFAULT_INSTRUCTION_FILES,
  load_from_read_only_roots: p.load_from_read_only_roots ?? false,
});

export function ProjectsView({ selected }: { selected: string | null }) {
  const t = useT();
  const toast = useToast();
  const { isPhone } = useViewport();
  const list = useResource(projects.list);
  const presetList = useResource(presets.list);
  const providerList = useResource(providers.list);
  const { machines, find: machineAt, uri: machineUri } = useMachines();
  const reloadList = list.reload;

  // Keep the list (and its order, #197) in sync with changes made elsewhere, e.g. sidebar reordering.
  useEffect(() => {
    const onChanged = () => void reloadList();
    window.addEventListener(PROJECTS_CHANGED, onChanged);
    return () => window.removeEventListener(PROJECTS_CHANGED, onChanged);
  }, [reloadList]);

  const isNew = selected === "new";
  const current = !isNew ? (list.data?.find((p) => p.id === selected) ?? null) : null;

  const [form, setForm] = useState<ProjectForm>(blankForm);
  const [draftRoots, setDraftRoots] = useState<CreateProjectRootInput[]>([]);
  const [addingRoot, setAddingRoot] = useState(false);
  const [newAlias, setNewAlias] = useState("");
  const [newPath, setNewPath] = useState("");
  const [newReadOnly, setNewReadOnly] = useState(false);
  /** The other machine the new root is on (#100, #322), when `newRemote`. */
  const [newHost, setNewHost] = useState<Place>("");
  const [newRemote, setNewRemote] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [tab, setTab] = useState<ProjectTab>("roots");
  const tabRef = useRef<HTMLDivElement>(null);
  /** The tabs' contents slide past each other, the way the pill goes. */
  const showTab = (next: ProjectTab) =>
    slidePane({
      pane: () => tabRef.current,
      side: () => (TABS.indexOf(next) > TABS.indexOf(tab) ? "right" : "left"),
      change: () => setTab(next),
    });
  const docCount = useProjectDocCount(current?.id ?? null);
  const nameInputRef = useRef<HTMLInputElement>(null);

  useAutoSelect("projects", list.data, selected);

  useResetOn([current?.id, current?.updated_at, isNew], () => {
    setForm(current ? toForm(current) : blankForm);
    setDraftRoots([]);
    setAddingRoot(false);
    setNewAlias("");
    setNewPath("");
    setNewReadOnly(false);
    setNewRemote(false);
    setNewHost("");
    setError(null);
  });

  useResetOn([current?.id], () => setTab("roots"));

  const presetName = (id?: string | null) =>
    id ? (presetList.data?.find((p) => p.id === id)?.name ?? null) : null;

  const setField = <K extends keyof ProjectForm>(k: K, v: ProjectForm[K]) =>
    setForm((prev) => ({ ...prev, [k]: v }));

  const saveProject = async () => {
    const name = form.name.trim();
    if (!name) {
      setError("Project name must not be empty");
      nameInputRef.current?.focus();
      return;
    }
    setSaving(true);
    setError(null);
    try {
      if (current) {
        await projects.update(current.id, {
          name,
          description: form.description.trim() || null,
          default_preset_id: form.default_preset_id || null,
          default_provider_id: form.default_provider_id || null,
          default_model: form.default_model.trim() || null,
          instructions: form.instructions.trim() ? form.instructions : null,
          auto_load_instructions: form.auto_load_instructions,
          instruction_files: form.instruction_files,
          load_from_read_only_roots: form.load_from_read_only_roots,
        });
        await list.reload();
        toast(t("projects.saved"));
      } else {
        const created = await projects.create({
          name,
          description: form.description.trim() || null,
          default_preset_id: form.default_preset_id || null,
          default_provider_id: form.default_provider_id || null,
          default_model: form.default_model.trim() || null,
          instructions: form.instructions.trim() ? form.instructions : null,
          auto_load_instructions: form.auto_load_instructions,
          instruction_files: form.instruction_files,
          load_from_read_only_roots: form.load_from_read_only_roots,
          roots: draftRoots,
        });
        await list.reload();
        toast(t("projects.created"));
        navigate("projects", created.id);
      }
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  const deleteProject = async () => {
    setConfirmDelete(false);
    if (!current) return;
    setError(null);
    try {
      await projects.remove(current.id);
      await list.reload();
      toast(t("projects.deleted"));
      navigate("projects");
    } catch (e) {
      setError(errorText(e));
    }
  };

  const rootHost = newRemote ? newHost : "";
  const resetNewRoot = () => {
    setAddingRoot(false);
    setNewAlias("");
    setNewPath("");
    setNewReadOnly(false);
    setNewRemote(false);
    setNewHost("");
  };
  const pickHost = (id: Place) => {
    setNewHost(id);
    // Start at the machine's default folder.
    const def = machineAt(id)?.default_path;
    if (def && !newPath.trim()) setNewPath(def);
  };

  type AnyRoot = Pick<CreateProjectRootInput, "path" | "read_only" | "ssh_host_id" | "remote_node_id">;
  const rootPath = (r: AnyRoot) => machineUri(placeOfRoot(r), r.path);
  const locationBadge = (r: AnyRoot) => {
    const place = placeOfRoot(r);
    if (!place) return <span className="ssh-badge local">{t("ssh.root.local")}</span>;
    const m = machineAt(place);
    return (
      <span className={`ssh-badge ${r.read_only ? "warn" : ""}`} title={m && machineHint(t, m)}>
        <ServerIcon size={11} />
        {m ? machineLabel(t, m) : "?"}
      </span>
    );
  };
  const shownRoots: AnyRoot[] = current ? current.roots : draftRoots;

  const handleAddRoot = async () => {
    const alias = newAlias.trim();
    const path = newPath.trim();
    if (!alias || !path || (newRemote && !newHost)) return;
    setError(null);
    if (current) {
      try {
        await projects.addRoot(current.id, {
          alias,
          path,
          is_primary: current.roots.length === 0,
          read_only: newReadOnly,
          ...rootPlace(rootHost),
        });
        await list.reload();
        resetNewRoot();
        toast(t("projects.rootAdded"));
      } catch (e) {
        setError(errorText(e));
      }
    } else {
      setDraftRoots((prev) => [
        ...prev,
        {
          alias,
          path,
          is_primary: prev.length === 0,
          read_only: newReadOnly,
          ...rootPlace(rootHost),
        },
      ]);
      resetNewRoot();
    }
  };

  const setPrimaryRoot = async (root: ProjectRoot) => {
    if (!current) return;
    setError(null);
    try {
      await projects.updateRoot(current.id, root.id, { is_primary: true });
      await list.reload();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const toggleReadOnlyRoot = async (root: ProjectRoot) => {
    if (!current) return;
    setError(null);
    try {
      await projects.updateRoot(current.id, root.id, { read_only: !root.read_only });
      await list.reload();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const toggleRootInstructions = async (root: ProjectRoot) => {
    if (!current) return;
    const effective =
      root.instructions_enabled ?? (!root.read_only || Boolean(current.load_from_read_only_roots));
    setError(null);
    try {
      await projects.updateRoot(current.id, root.id, { instructions_enabled: !effective });
      await list.reload();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const removeRoot = async (root: ProjectRoot) => {
    if (!current) return;
    setError(null);
    try {
      await projects.removeRoot(current.id, root.id);
      await list.reload();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const moveRoot = async (idx: number, delta: -1 | 1) => {
    if (!current) return;
    const next = idx + delta;
    if (next < 0 || next >= current.roots.length) return;
    const ids = current.roots.map((r) => r.id);
    [ids[idx], ids[next]] = [ids[next], ids[idx]];
    setError(null);
    try {
      await projects.reorderRoots(current.id, ids);
      await list.reload();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const presetOptions = [
    { value: "", label: t("projects.defaultPresetNone") },
    ...(presetList.data ?? []).map((p) => ({ value: p.id, label: p.name })),
  ];

  const providerOptions = [
    { value: "", label: t("projects.defaultProviderNone") },
    ...(providerList.data ?? [])
      .filter((p) => p.is_enabled)
      .map((p) => ({ value: p.id, label: p.name })),
  ];

  if (list.loading && list.data === null) {
    return (
      <>
        <HeaderActions>
          <AddButton
            label={isPhone ? t("projects.newShort") : t("projects.new")}
            onClick={() => navigate("projects", "new")}
          />
        </HeaderActions>
        <ErrorBar error={list.error} />
        {!list.error && <SettingsLoading />}
      </>
    );
  }

  if (list.data?.length === 0 && !isNew) {
    return (
      <>
        <HeaderActions>
          <AddButton label={isPhone ? t("projects.newShort") : t("projects.new")} onClick={() => navigate("projects", "new")} />
        </HeaderActions>
        <ErrorBar error={list.error} />
        <EmptyState
          icon={<FolderIcon size={20} />}
          title={t("projects.emptyTitle")}
          action={{ label: t("projects.new"), onClick: () => navigate("projects", "new") }}
        >
          {t("projects.emptyHint")}
        </EmptyState>
      </>
    );
  }

  const projectsList = list.data ?? [];

  const detailContent = (current || isNew) && (
    <div data-pane="" className="proj-detail">
      <ErrorBar error={error ?? list.error} onDismiss={() => setError(null)} />

      {current && (
        <SegmentedControl<ProjectTab>
          className="proj-tabs"
          size="sm"
          full={isPhone}
          value={tab}
          ariaLabel={current.name}
          onChange={(next) => next !== tab && showTab(next)}
          options={[
            { value: "roots", label: t("projects.tabRoots", { count: shownRoots.length }) },
            { value: "knowledge", label: docCount == null ? t("knowledge.title") : t("projects.tabKnowledge", { count: docCount }) },
            { value: "instructions", label: t("projects.tabInstructions") },
          ]}
        />
      )}

      <div ref={tabRef} className="proj-tab">
        {/* Knowledge base (#109) */}
        {current && tab === "knowledge" && <ProjectKnowledgeCard projectId={current.id} />}

        {(!current || tab === "roots") && (
        <>
        {/* Identity & Defaults */}
        <section className="proj-card">
          <div className="proj-card-head">
            <h2>{t("projects.identityTitle")}</h2>
          </div>
          <div className="proj-grid-2">
            <Field label={t("projects.name")}>
              <input
                ref={nameInputRef}
                type="text"
                value={form.name}
                placeholder={t("projects.namePlaceholder")}
                onChange={(e) => setField("name", e.target.value)}
              />
            </Field>
            <Field label={t("projects.defaultPreset")}>
              <Select
                value={form.default_preset_id}
                options={presetOptions}
                onChange={(v) => setField("default_preset_id", v)}
                aria-label={t("projects.defaultPreset")}
              />
            </Field>
          </div>
          <div className="proj-grid-2">
            <Field label={t("projects.defaultProvider")}>
              <Select
                value={form.default_provider_id}
                options={providerOptions}
                onChange={(v) => setField("default_provider_id", v)}
                aria-label={t("projects.defaultProvider")}
              />
            </Field>
            <Field label={t("projects.defaultModel")}>
              <input
                type="text"
                value={form.default_model}
                placeholder={t("projects.defaultModelPlaceholder")}
                onChange={(e) => setField("default_model", e.target.value)}
              />
            </Field>
          </div>
          <Field label={t("projects.description")}>
            <input
              type="text"
              value={form.description}
              placeholder={t("projects.descriptionPlaceholder")}
              onChange={(e) => setField("description", e.target.value)}
            />
          </Field>
        </section>

        {/* Workspace Roots */}
        <section className="proj-card">
          <div className="proj-card-head">
            <div>
              <h2>
                {t("projects.rootsTitle")}
                {shownRoots.some(placeOfRoot) && (
                  <span className="ssh-root-count">
                    {" · "}
                    {t("ssh.root.count", {
                      local: shownRoots.filter((r) => !placeOfRoot(r)).length,
                      remote: shownRoots.filter(placeOfRoot).length,
                    })}
                  </span>
                )}
              </h2>
              {!isPhone && <p className="proj-card-desc">{t("projects.rootsDesc")}</p>}
            </div>
            <button
              type="button"
              className="btn small"
              onClick={() => setAddingRoot((o) => !o)}
            >
              <PlusIcon size={13} />
              {t("projects.addRoot")}
            </button>
          </div>

          {addingRoot && (
            <div className="proj-add-root-form">
              <div className="ssh-root-kind">
                <Field label={t("ssh.root.location")}>
                  <SegmentedControl<"local" | "remote">
                    size="sm"
                    ariaLabel={t("ssh.root.location")}
                    value={newRemote ? "remote" : "local"}
                    onChange={(v) => {
                      const remote = v === "remote";
                      setNewRemote(remote);
                      setNewPath("");
                      if (remote && !newHost && machines.length > 0) pickHost(machines[0].place);
                    }}
                    options={[
                      { value: "local", label: t("ssh.root.local") },
                      { value: "remote", label: t("node.root.remote") },
                    ]}
                  />
                </Field>
                {newRemote && (
                  <Field label={t("node.root.remote")}>
                    {machines.length === 0 ? (
                      <span className="muted">{t("node.root.none")}</span>
                    ) : (
                      <Select
                        value={newHost || null}
                        placeholder={t("node.root.pick")}
                        ariaLabel={t("node.root.remote")}
                        icon={<ServerIcon size={13} />}
                        onChange={(v) => {
                          setNewPath("");
                          pickHost(v);
                        }}
                        options={machines.map((m) => ({ value: m.place, label: machineLabel(t, m), description: machineHint(t, m) }))}
                      />
                    )}
                  </Field>
                )}
              </div>
              <div className="proj-grid-2">
                <Field label={t("projects.rootAlias")}>
                  <input
                    type="text"
                    value={newAlias}
                    placeholder={t("projects.rootAliasPlaceholder")}
                    onChange={(e) => setNewAlias(e.target.value)}
                  />
                </Field>
                <Field
                  label={newRemote ? t("ssh.root.remotePath") : t("projects.rootPath")}
                  hint={
                    newRemote && newHost ? (
                      <span className="ssh-browse-note">
                        <ServerIcon size={11} />
                        {t("ssh.root.browsingRemote")} · {machineUri(newHost, newPath.trim() || "~")}
                      </span>
                    ) : undefined
                  }
                >
                  <WorkspacePathPicker
                    key={rootHost || "local"}
                    place={rootHost}
                    placeName={machineAt(rootHost)?.name}
                    value={newPath}
                    onChange={(v) => {
                      setNewPath(v);
                      if (!newAlias.trim() && v.trim()) {
                        const base = v.replace(/\/+$/, "").split("/").pop() ?? "";
                        if (/^[a-zA-Z0-9._-]+$/.test(base)) setNewAlias(base);
                      }
                    }}
                    placeholder={newRemote ? "/srv/train" : t("projects.rootPathPlaceholder")}
                    ariaLabel={t("projects.rootPath")}
                  />
                </Field>
              </div>
              <div className="proj-add-root-footer">
                <Checkbox
                  checked={newReadOnly}
                  onChange={setNewReadOnly}
                  label={t("projects.rootReadOnly")}
                />
                <div className="row gap-xs">
                  <button
                    type="button"
                    className="btn ghost small"
                    onClick={resetNewRoot}
                  >
                    {t("common.cancel")}
                  </button>
                  <button
                    type="button"
                    className="btn primary small"
                    disabled={!newAlias.trim() || !newPath.trim() || (newRemote && !newHost)}
                    onClick={() => void handleAddRoot()}
                  >
                    {newRemote ? t("ssh.root.attach") : t("projects.addRoot")}
                  </button>
                </div>
              </div>
            </div>
          )}

          <div className="proj-roots-list">
            {current ? (
              current.roots.length === 0 ? (
                <div className="muted">{t("projects.noRoots")}</div>
              ) : (
                current.roots.map((root, idx) => (
                  <div key={root.id} className={`proj-root-row ${root.is_primary ? "is-primary" : ""}`}>
                    <div className="proj-root-left">
                      {!isPhone && current.roots.length > 1 && (
                        <div className="proj-root-reorder">
                          <button
                            type="button"
                            disabled={idx === 0}
                            aria-label={t("projects.moveUp")}
                            title={t("projects.moveUp")}
                            onClick={() => void moveRoot(idx, -1)}
                          >
                            ▲
                          </button>
                          <button
                            type="button"
                            disabled={idx === current.roots.length - 1}
                            aria-label={t("projects.moveDown")}
                            title={t("projects.moveDown")}
                            onClick={() => void moveRoot(idx, 1)}
                          >
                            ▼
                          </button>
                        </div>
                      )}
                      <span className="proj-root-alias-chip">{root.alias}</span>
                      <span className="proj-root-path-text" title={rootPath(root)}>
                        {rootPath(root)}
                      </span>
                    </div>
                    <div className="proj-root-actions">
                      {locationBadge(root)}
                      {root.is_primary ? (
                        <span className="proj-badge primary">
                          {isPhone ? t("projects.rootPrimary") : t("projects.rootPrimaryCwd")}
                        </span>
                      ) : (
                        <button
                          type="button"
                          className="proj-root-link-btn"
                          onClick={() => void setPrimaryRoot(root)}
                        >
                          {t("projects.setPrimary")}
                        </button>
                      )}
                      <button
                        type="button"
                        className={`proj-badge ${root.read_only ? "ro" : "rw"}`}
                        onClick={() => void toggleReadOnlyRoot(root)}
                        title={root.read_only ? t("projects.rootReadOnly") : t("projects.rootReadWrite")}
                      >
                        {root.read_only
                          ? t("projects.rootReadOnly")
                          : isPhone
                            ? t("projects.rootRwShort").toUpperCase()
                            : t("projects.rootReadWrite")}
                      </button>
                      {!placeOfRoot(root) && (() => {
                        const instOn =
                          root.instructions_enabled ??
                          (!root.read_only || Boolean(current.load_from_read_only_roots));
                        return (
                          <button
                            type="button"
                            className={`proj-badge ${instOn ? "ok" : "ro"}`}
                            onClick={() => void toggleRootInstructions(root)}
                            title={instOn ? t("projects.rootInstructionsOn") : t("projects.rootInstructionsOff")}
                          >
                            {instOn ? t("projects.rootInstructionsOn") : t("projects.rootInstructionsOff")}
                          </button>
                        );
                      })()}
                      <button
                        type="button"
                        className="proj-root-link-btn danger"
                        aria-label={t("projects.removeRoot")}
                        title={t("projects.removeRoot")}
                        onClick={() => void removeRoot(root)}
                      >
                        <XIcon size={13} />
                      </button>
                    </div>
                  </div>
                ))
              )
            ) : draftRoots.length === 0 ? (
              <div className="muted">{t("projects.noRoots")}</div>
            ) : (
              draftRoots.map((root, idx) => (
                <div key={`${root.alias}-${idx}`} className={`proj-root-row ${root.is_primary ? "is-primary" : ""}`}>
                  <div className="proj-root-left">
                    <span className="proj-root-alias-chip">{root.alias}</span>
                    <span className="proj-root-path-text" title={rootPath(root)}>
                      {rootPath(root)}
                    </span>
                  </div>
                  <div className="proj-root-actions">
                    {locationBadge(root)}
                    {root.is_primary ? (
                      <span className="proj-badge primary">{t("projects.rootPrimaryCwd")}</span>
                    ) : (
                      <button
                        type="button"
                        className="proj-root-link-btn"
                        onClick={() =>
                          setDraftRoots((prev) =>
                            prev.map((r, i) => ({ ...r, is_primary: i === idx })),
                          )
                        }
                      >
                        {t("projects.setPrimary")}
                      </button>
                    )}
                    <button
                      type="button"
                      className={`proj-badge ${root.read_only ? "ro" : "rw"}`}
                      onClick={() =>
                        setDraftRoots((prev) =>
                          prev.map((r, i) => (i === idx ? { ...r, read_only: !r.read_only } : r)),
                        )
                      }
                    >
                      {root.read_only ? t("projects.rootReadOnly") : t("projects.rootReadWrite")}
                    </button>
                    <button
                      type="button"
                      className="proj-root-link-btn danger"
                      aria-label={t("projects.removeRoot")}
                      onClick={() =>
                        setDraftRoots((prev) => {
                          const next = prev.filter((_, i) => i !== idx);
                          if (next.length > 0 && !next.some((r) => r.is_primary)) {
                            next[0] = { ...next[0], is_primary: true };
                          }
                          return next;
                        })
                      }
                    >
                      <XIcon size={13} />
                    </button>
                  </div>
                </div>
              ))
            )}
          </div>
        </section>

        </>
        )}

        {/* Project instructions & AGENTS.md discovery (#207) */}
        {(!current || tab === "instructions") && (
        <ProjectInstructionsCard
          projectId={current?.id ?? null}
          revision={current?.updated_at ?? ""}
          autoLoad={form.auto_load_instructions}
          loadFromReadOnly={form.load_from_read_only_roots}
          instructionFiles={form.instruction_files}
          instructions={form.instructions}
          onAutoLoadChange={(v) => setField("auto_load_instructions", v)}
          onLoadFromReadOnlyChange={(v) => setField("load_from_read_only_roots", v)}
          onInstructionFilesChange={(v) => setField("instruction_files", v)}
          onInstructionsChange={(v) => setField("instructions", v)}
        />
        )}

        {(!current || tab !== "knowledge") && (
        <div className="row actions proj-actions">
          <button
            type="button"
            className="primary"
            disabled={saving}
            onClick={() => void saveProject()}
          >
            {current ? t("projects.save") : t("common.create")}
          </button>
          {isNew && (
            <button
              type="button"
              className="ghost"
              disabled={saving}
              onClick={() => navigate("projects")}
            >
              {t("common.cancel")}
            </button>
          )}
          <span className="spacer" />
          {current && (
            <button
              type="button"
              className="danger-outline"
              onClick={() => setConfirmDelete(true)}
            >
              {t("projects.delete")}
            </button>
          )}
        </div>
        )}
      </div>
    </div>
  );

  return (
    <>
      <HeaderActions>
        <AddButton
          label={isPhone ? t("projects.newShort") : t("projects.new")}
          onClick={() => navigate("projects", "new")}
        />
      </HeaderActions>

      {isPhone ? (
        <>
          <div className="proj-mobile-pills">
            {projectsList.map((p) => (
              <button
                key={p.id}
                type="button"
                className={`proj-mobile-pill ${current?.id === p.id ? "active" : ""}`}
                aria-current={current?.id === p.id || undefined}
                onClick={() => navigate("projects", p.id)}
              >
                {current?.id === p.id && <ItemHighlight />}
                {p.name} ({p.roots.length})
              </button>
            ))}
          </div>
          {detailContent}
        </>
      ) : projectsList.length === 0 ? (
        <div className="proj-layout single">{detailContent}</div>
      ) : (
        <div className="proj-layout">
          <aside className="proj-list">
            {projectsList.map((p) => {
              const pName = presetName(p.default_preset_id);
              const meta = [
                t("projects.rootCount", { count: p.roots.length }),
                pName ?? t("projects.defaultProviderNone"),
              ].join(" · ");
              const active = current?.id === p.id;
              return (
                <button
                  key={p.id}
                  type="button"
                  className={`proj-list-item ${active ? "active" : ""}`}
                  aria-current={active || undefined}
                  onClick={() => navigate("projects", p.id)}
                >
                  {active && <ItemHighlight />}
                  <div className="min-w-0">
                    <div className="proj-list-item-name">{p.name}</div>
                    <div className="proj-list-item-meta">{meta}</div>
                  </div>
                  {active && <span className="welcome-proj-dot" />}
                </button>
              );
            })}
          </aside>
          {detailContent}
        </div>
      )}

      <AnimatePresence>
        {confirmDelete && current && (
          <ConfirmModal
            title={t("projects.deleteTitle")}
            body={t("projects.deleteBody", { name: current.name })}
            confirmLabel={t("common.delete")}
            cancelLabel={t("common.cancel")}
            danger
            onClose={() => setConfirmDelete(false)}
            onConfirm={() => void deleteProject()}
          />
        )}
      </AnimatePresence>
    </>
  );
}
