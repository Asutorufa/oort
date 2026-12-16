import { useEffect, useMemo, useState } from "react";
import { projects as projectsApi, PROJECTS_CHANGED, sessions } from "../api";
import type { BranchPoint, Project, SessionBranchesResponse } from "../api/types";

/** Cached projects by id so switching chats in a project renders the header row on frame 1. */
const projectCache = new Map<string, Project>();

export function useSessionProjectAndBranches(
  id: string,
  sessionProjectId: string | null,
  msgCount: number,
) {
  const [project, setProject] = useState<Project | null>(() =>
    sessionProjectId ? (projectCache.get(sessionProjectId) ?? null) : null,
  );
  useEffect(() => {
    if (!sessionProjectId) {
      setProject(null);
      return;
    }
    const cached = projectCache.get(sessionProjectId);
    if (cached) setProject(cached);
    let active = true;
    const load = () => {
      projectsApi
        .get(sessionProjectId)
        .then((p) => {
          projectCache.set(sessionProjectId, p);
          if (active) setProject(p);
        })
        .catch(() => {
          if (active) setProject(null);
        });
    };
    load();
    window.addEventListener(PROJECTS_CHANGED, load);
    return () => {
      active = false;
      window.removeEventListener(PROJECTS_CHANGED, load);
    };
  }, [sessionProjectId]);

  const resolvedProject =
    project && project.id === sessionProjectId
      ? project
      : sessionProjectId
        ? (projectCache.get(sessionProjectId) ?? null)
        : null;

  const [branchesResp, setBranchesResp] = useState<SessionBranchesResponse | null>(null);
  useEffect(() => {
    let live = true;
    sessions
      .branches(id)
      .then((res) => {
        if (live) setBranchesResp(res);
      })
      .catch(() => {
        if (live) setBranchesResp(null);
      });
    return () => {
      live = false;
    };
  }, [id, msgCount]);

  const branchPoints = useMemo(() => {
    const m = new Map<number, BranchPoint>();
    for (const bp of branchesResp?.branch_points ?? []) {
      m.set(bp.fork_point_seq, bp);
    }
    return m;
  }, [branchesResp]);

  return { project: resolvedProject, branchesResp, branchPoints };
}
