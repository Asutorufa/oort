import { AnimatePresence } from "motion/react";
import { useState, type ReactNode } from "react";
import { errorText } from "../../api";
import { plugins, type HookRun, type Plugin } from "../../api/plugins";
import { DownloadIcon, PuzzleIcon, RefreshIcon } from "../../brand/Icons";
import { ConfirmModal, ErrorBar } from "../../components/common";
import { EmptyState, SettingsLoading, useAutoSelect } from "../../components/settings/MasterDetail";
import { SegmentedControl } from "../../components/ui";
import { WorkspacePathPicker } from "../../components/workspace/WorkspacePathPicker";
import { navigate, replace } from "../../hooks/useHashRoute";
import { useResource } from "../../hooks/useResource";
import { useViewport } from "../../hooks/useViewport";
import { useI18n, type T } from "../../i18n";
import { AuAction, AuDialog, AuDot, AuField, AuHead, AuInput, AuMore, AuPill, AuPrimary, AuSection, AuShell, useChange } from "./kit";

/** "v0.1.0 · 2 skills · 1 hook": the two things that say most about it. */
function summary(p: Plugin, t: T): string {
  const parts = [
    p.skills.length > 0 && t("plug.skills", { count: p.skills.length }),
    p.hooks.some((h) => h.mode === "persistent") ? "persistent NDJSON" : p.hooks.length > 0 && t("plug.hooks", { count: p.hooks.length }),
    p.triggers.length > 0 && `[[triggers]] ${p.triggers[0].kind}`,
    p.mcp_servers.length > 0 && (p.ui_renderers.length ? "MCP + Sandboxed UI" : "MCP"),
    p.channels.length > 0 && "[[channels]]",
    !!p.chat_scenes?.length && t("plug.scenes", { count: p.chat_scenes.length }),
    p.context_providers?.[0] && `@${p.context_providers[0].prefix}:`,
  ].filter((x): x is string => !!x);
  if (p.needs_review && p.enabled) return [t("plug.needsReview"), parts[0]].filter(Boolean).join(" · ");
  if (!p.enabled) return [t("plug.disabled"), parts[0]].filter(Boolean).join(" · ");
  return [`v${p.version}`, ...parts.slice(0, 2)].join(" · ");
}

export function PluginsView({ selected }: { selected: string | null }) {
  const { t } = useI18n();
  const { data, error, loading, reload } = useResource(() => plugins.list());
  const change = useChange(reload);
  const [installing, setInstalling] = useState(false);
  const ids = data ? [...data.plugins, ...data.broken] : null;
  useAutoSelect("plugins", ids, selected);
  if (loading && !data) return <SettingsLoading />;
  const current = data?.plugins.find((p) => p.id === selected);
  const broken = data?.broken.find((b) => b.id === selected);
  return (
    <>
      <AuPrimary label={t("plug.install")} short={t("plug.installShort")} onClick={() => setInstalling(true)}>
        <button type="button" className="head-action" onClick={() => void change(() => plugins.reload(), t("plug.reloaded"))}>
          <RefreshIcon size={15} />
          {t("plug.reload")}
        </button>
      </AuPrimary>
      <ErrorBar error={error ?? (data?.warnings.length ? data.warnings.join("\n") : null)} />
      {ids?.length === 0 && (
        <EmptyState icon={<PuzzleIcon size={22} />} title={t("plug.empty.title")} action={{ label: t("plug.install"), onClick: () => setInstalling(true) }}>
          {t("plug.empty.body", { dir: data?.dir ?? "" })}
        </EmptyState>
      )}
      {data && !!ids?.length && (
        <AuShell
          label={t("nav.plugins")}
          items={[
            ...data.plugins.map((p) => ({ id: p.id, title: p.id, sub: summary(p, t), state: !p.enabled ? ("off" as const) : p.needs_review ? ("warn" as const) : ("on" as const) })),
            ...data.broken.map((b) => ({ id: b.id, title: b.id, sub: t("plug.broken"), state: "warn" as const })),
          ]}
          selected={selected}
          onSelect={(id) => navigate("plugins", id)}
        >
          {current && <PluginDetail key={current.id} plugin={current} reload={reload} />}
          {broken && (
            <AuSection title={t("plug.broken")}>
              <p className="mono au-error">{broken.error}</p>
              <p className="mono au-muted">{broken.dir}</p>
            </AuSection>
          )}
        </AuShell>
      )}
      <AnimatePresence>
        {installing && (
          <InstallDialog
            onClose={() => setInstalling(false)}
            onSaved={async (p) => {
              setInstalling(false);
              await reload();
              navigate("plugins", p.id);
            }}
          />
        )}
      </AnimatePresence>
    </>
  );
}

function PluginDetail({ plugin: p, reload }: { plugin: Plugin; reload: () => Promise<void> }) {
  const { t } = useI18n();
  const { isPhone } = useViewport();
  const change = useChange(reload);
  const runs = useResource(() => plugins.hookRuns(p.id), 5_000);
  const [dialog, setDialog] = useState<"review" | "remove" | null>(null);
  const active = p.enabled && !p.needs_review;
  const toggle = (on: boolean) => {
    if (!on) return void change(() => plugins.disable(p.id));
    // Nothing of a plugin runs before its commands were seen.
    if (p.needs_review) return setDialog("review");
    void change(() => plugins.enable(p.id, p.digest));
  };
  const more = <AuMore entries={[{ label: t("plug.uninstall"), danger: true, onClick: () => setDialog("remove") }]} />;
  const update = p.source === "git" && <AuAction icon={<DownloadIcon size={15} />} label={t("plug.update")} onClick={() => void change(() => plugins.update(p.id), t("plug.updated"))} />;
  const adapters = [
    ...p.triggers.map((x) => `${x.id} (${x.kind}) → ${x.command}`),
    ...p.channels.map((c) => `${c.kind} (channel) → ${c.command}`),
    ...(p.context_providers ?? []).map((c) => `@${c.prefix}: ${c.label ?? c.id} (context) → ${c.command}`),
  ];
  return (
    <>
      <AuHead
        title={p.name}
        badge={
          !isPhone && (
            <AuPill mono tone={p.enabled && p.needs_review ? "warn" : "accent"}>
              {p.enabled && p.needs_review ? t("plug.needsReview") : `v${p.version}`}
            </AuPill>
          )
        }
        sub={isPhone ? `v${p.version} · oort-plugin.toml` : `${p.short_dir}/oort-plugin.toml`}
        mono
        checked={active}
        onToggle={toggle}
        toggleLabel={t("plug.enable")}
        actions={update}
        more={more}
      />

      <AuSection title={t("plug.bundle")} note={!isPhone && <span className="au-muted">{t("plug.namespaced")}</span>}>
        {isPhone ? (
          <div className="au-card">
            {p.skills.map((s) => (
              <span key={s}>{`${p.id}:${s} (Skill)`}</span>
            ))}
            {p.mcp_servers.map((s) => (
              <span key={s.name}>{`${s.name} (MCP)`}</span>
            ))}
            {p.presets.map((s) => (
              <span key={s}>{`${p.id}:${s} (Preset)`}</span>
            ))}
            {p.sticker_packs.map((s) => (
              <span key={s}>{`${s} (Stickers)`}</span>
            ))}
            {p.ui_renderers.map((r) => (
              <span key={r.tool}>{`${r.entry} (Sandboxed UI)`}</span>
            ))}
            {p.chat_scenes?.map((s) => (
              <span key={s.id}>{`${s.name} (Chat scene)`}</span>
            ))}
            {adapters.map((a) => (
              <span key={a}>{a}</span>
            ))}
            {!adapters.length && <span className="quiet">{`[[triggers]] / [[channels]] ${t("plug.declared", { count: 0 })}`}</span>}
          </div>
        ) : (
          <div className="au-grid two">
            <Primitive title={t("plug.skillsCard", { count: p.skills.length })} rows={p.skills.map((s) => `${p.id}:${s}`)} />
            <Primitive
              title={t(p.sticker_packs.length ? "plug.mcpPresetsStickers" : "plug.mcpPresets")}
              rows={[...p.mcp_servers.map((s) => `${s.name} (${s.command})`), ...p.presets.map((s) => `${p.id}:${s}`), ...p.sticker_packs.map((s) => `${s} (Stickers)`)]}
            />
            <Primitive title={t("plug.renderers")} note="allow-scripts" rows={[...p.ui_renderers.map((r) => `${r.tool} → ${r.entry}`), ...(p.chat_scenes ?? []).map((s) => `${s.name} (Chat scene${s.schedule ? `, ${s.schedule}` : ""}) → ${s.entry}`)]} />
            <Primitive title={t("plug.adapters")} note="[[triggers]] / [[channels]]" rows={adapters} />
          </div>
        )}
      </AuSection>

      {p.hooks.length > 0 && (
        <AuSection
          title={t("plug.lifecycle")}
          sub={isPhone ? undefined : t("plug.lifecycleSub")}
          note={
            isPhone && (
              <AuPill mono>
                {p.hooks[0].events.join(", ")} · {p.hooks[0].mode}
              </AuPill>
            )
          }
        >
          {p.hooks.map((h) => {
            const events = h.events.join(", ");
            const last = runs.data?.find((r) => h.events.includes("*") || h.events.includes(r.event));
            return (
              <div key={`${events} ${h.command}`} className="au-hook">
                <div className="au-row-main">
                  {!isPhone && (
                    <AuPill mono>
                      {events} · {h.mode}
                    </AuPill>
                  )}
                  <span className="mono au-row-text" title={h.command}>
                    {h.command}
                  </span>
                </div>
                <span className="mono au-row-facts">{isPhone ? (last ? `${last.duration_ms} ms` : `${h.timeout_ms} ms`) : `${t("plug.match", { what: h.match_tools.join(", ") })} · ${h.timeout_ms} ms`}</span>
              </div>
            );
          })}
        </AuSection>
      )}

      {p.hooks.length > 0 && !isPhone && (
        <AuSection title={t("plug.runs")} note={<span className="au-muted">{t("plug.latest")}</span>} className="au-stream">
          <div className="au-rows">
            {(runs.data ?? []).map((r) => (
              <HookRunRow key={r.id} run={r} />
            ))}
            {runs.data?.length === 0 && <div className="au-row au-muted">{t("plug.noRuns")}</div>}
          </div>
        </AuSection>
      )}

      <AnimatePresence>
        {dialog === "review" && (
          <AuDialog
            icon={<PuzzleIcon size={18} />}
            title={t("plug.reviewTitle")}
            sub={t("plug.reviewSub")}
            foot={p.id}
            submitLabel={t("plug.approve")}
            onClose={() => setDialog(null)}
            onSubmit={async () => {
              setDialog(null);
              await change(() => plugins.enable(p.id, p.digest));
            }}
          >
            {p.commands.length ? (
              <div className="au-commands">
                {p.commands.map((c) => (
                  <div key={`${c.section} ${c.note} ${c.command}`}>
                    <span className="au-muted mono">
                      [[{c.section}]] {c.note}
                    </span>
                    <code>{c.command}</code>
                  </div>
                ))}
              </div>
            ) : (
              <p className="au-muted">{t("plug.reviewNone")}</p>
            )}
          </AuDialog>
        )}
        {dialog === "remove" && (
          <ConfirmModal
            title={t("plug.uninstallTitle")}
            body={t(p.source === "link" ? "plug.unlinkBody" : "plug.uninstallBody", { dir: p.dir })}
            confirmLabel={t("plug.uninstall")}
            cancelLabel={t("common.cancel")}
            onClose={() => setDialog(null)}
            onConfirm={async () => {
              setDialog(null);
              if (await change(() => plugins.remove(p.id))) replace("plugins");
            }}
          />
        )}
      </AnimatePresence>
    </>
  );
}

function Primitive({ title, note, rows }: { title: string; note?: ReactNode; rows: string[] }) {
  const { t } = useI18n();
  return (
    <div className="au-card">
      <div className="au-card-head">
        <span className="au-label">{title}</span>
        {note && <span className="mono au-muted">{note}</span>}
      </div>
      {rows.map((r) => (
        <span key={r} title={r}>
          {r}
        </span>
      ))}
      {!rows.length && <span className="quiet">{t("plug.noneDeclared")}</span>}
    </div>
  );
}

function HookRunRow({ run }: { run: HookRun }) {
  const state = run.action === "error" ? "danger" : run.action === "block" ? "warn" : "on";
  const detail = run.detail?.split("\n")[0];
  return (
    <div className="au-row" title={run.detail ?? undefined}>
      <div className="au-row-main">
        <AuDot state={state} />
        <span className="mono au-row-text">
          {[run.event, run.tool].filter(Boolean).join(" · ")} → {run.action}
          {detail ? ` (${detail})` : ""}
        </span>
      </div>
      <span className={`mono au-row-facts ${state === "on" ? "ok" : state}`}>{run.duration_ms} ms</span>
    </div>
  );
}

function InstallDialog({ onClose, onSaved }: { onClose: () => void; onSaved: (p: Plugin) => void }) {
  const { t } = useI18n();
  const [from, setFrom] = useState<"git" | "folder">("git");
  const [url, setUrl] = useState("");
  const [dir, setDir] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const value = (from === "git" ? url : dir).trim();
  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      onSaved(from === "git" ? await plugins.install(value) : await plugins.link(value));
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };
  return (
    <AuDialog icon={<PuzzleIcon size={18} />} title={t("plug.install")} sub={t("plug.installSub")} submitLabel={t("plug.installShort")} onClose={onClose} onSubmit={submit} busy={busy} disabled={!value} error={error}>
      <SegmentedControl
        value={from}
        onChange={setFrom}
        size="sm"
        ariaLabel={t("plug.install")}
        options={[
          { value: "git", label: t("plug.fromGit") },
          { value: "folder", label: t("plug.fromFolder") },
        ]}
      />
      {from === "git" ? (
        <AuField label={t("plug.fromGit")}>
          <AuInput key="git" autoFocus label={t("plug.fromGit")} placeholder="https://github.com/owner/oort-plugin" value={url} onChange={setUrl} />
        </AuField>
      ) : (
        <AuField label={t("plug.fromFolder")}>
          <WorkspacePathPicker value={dir} onChange={setDir} ariaLabel={t("plug.fromFolder")} />
        </AuField>
      )}
    </AuDialog>
  );
}
