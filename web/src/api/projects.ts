/** First-class Projects with named multi-root workspaces (#62). */

import { request } from "./client";
import type {
  CreateProjectInput,
  CreateProjectRootInput,
  DiscoveryReport,
  PatchProjectInput,
  PatchProjectRootInput,
  Project,
  ProjectRoot,
} from "./types";

/** Dispatched on `window` whenever projects or their roots are created, updated, or deleted. */
export const PROJECTS_CHANGED = "oort:projects-changed";

function notifyChanged() {
  window.dispatchEvent(new Event(PROJECTS_CHANGED));
}

export const projects = {
  list: () => request<Project[]>("GET", "/projects"),
  get: (id: string) => request<Project>("GET", `/projects/${encodeURIComponent(id)}`),
  previewInstructions: (id: string) =>
    request<DiscoveryReport>("GET", `/projects/${encodeURIComponent(id)}/instructions`),
  create: async (input: CreateProjectInput) => {
    const res = await request<Project>("POST", "/projects", input);
    notifyChanged();
    return res;
  },
  update: async (id: string, patch: PatchProjectInput) => {
    const res = await request<Project>("PATCH", `/projects/${encodeURIComponent(id)}`, patch);
    notifyChanged();
    return res;
  },
  remove: async (id: string) => {
    await request<void>("DELETE", `/projects/${encodeURIComponent(id)}`);
    notifyChanged();
  },
  addRoot: async (projectId: string, input: CreateProjectRootInput) => {
    const res = await request<ProjectRoot>("POST", `/projects/${encodeURIComponent(projectId)}/roots`, input);
    notifyChanged();
    return res;
  },
  updateRoot: async (projectId: string, rootId: string, patch: PatchProjectRootInput) => {
    const res = await request<ProjectRoot>(
      "PATCH",
      `/projects/${encodeURIComponent(projectId)}/roots/${encodeURIComponent(rootId)}`,
      patch,
    );
    notifyChanged();
    return res;
  },
  removeRoot: async (projectId: string, rootId: string) => {
    await request<void>(
      "DELETE",
      `/projects/${encodeURIComponent(projectId)}/roots/${encodeURIComponent(rootId)}`,
    );
    notifyChanged();
  },
  /** Persists a user-defined project order; omitted projects keep their relative order after these. */
  reorder: async (projectIds: string[]) => {
    const res = await request<Project[]>("POST", "/projects/reorder", { project_ids: projectIds });
    notifyChanged();
    return res;
  },
  reorderRoots: async (projectId: string, rootIds: string[]) => {
    const res = await request<{ roots: ProjectRoot[] }>(
      "POST",
      `/projects/${encodeURIComponent(projectId)}/roots/reorder`,
      { root_ids: rootIds },
    );
    notifyChanged();
    return res.roots;
  },
};
