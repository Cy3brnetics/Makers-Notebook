// Typed wrappers around the wiki Tauri commands (see docs/wiki-manager.md,
// "Tauri commands"). Every command maps 1:1 to a method of
// mn_wiki::service::WikiService. `project` is the open project's root.
import { invoke } from "@tauri-apps/api/core";
import type {
  Applied,
  Checks,
  Created,
  ExportReport,
  GitWikiStatus,
  Generated,
  Graph,
  GraphFilter,
  Hit,
  Include,
  IndexKind,
  NewSource,
  PageRef,
  PageView,
  Plan,
  PromoteRequest,
  RenameRequest,
  Resolved,
  Scope,
  Snippet,
  Source,
  SourceHealth,
  SourcePatch,
  TemplateInfo,
  TitleHit,
  Tree,
  ZimArticle,
  ZimInfo,
} from "./types";

type P = string | null;

export const wikiApi = {
  // sources
  sources: (project: P) => invoke<SourceHealth[]>("wiki_sources", { project }),
  discover: (projects: string[]) => invoke<Source[]>("wiki_discover", { projects }),
  addSource: (source: NewSource) => invoke<Source>("wiki_add_source", { source }),
  removeSource: (id: string) => invoke<Source>("wiki_remove_source", { id }),
  updateSource: (id: string, patch: SourcePatch) => invoke<Source>("wiki_update_source", { id, patch }),
  refresh: (source: string | null) => invoke<SourceHealth[]>("wiki_refresh", { source }),
  include: (project: string, source: string, page: string) => invoke<void>("wiki_include", { project, source, page }),
  exclude: (project: string, source: string, page: string) => invoke<void>("wiki_exclude", { project, source, page }),
  includes: (project: string) => invoke<Include[]>("wiki_includes", { project }),

  // pages
  tree: (project: P) => invoke<Tree[]>("wiki_tree", { project }),
  page: (source: string, path: string, project: P) => invoke<PageView>("wiki_page", { source, path, project }),
  resolveLink: (source: string, path: string, target: string, wiki: boolean, project: P) =>
    invoke<Resolved>("wiki_resolve_link", { source, path, target, wiki, project }),

  // search and context
  search: (query: string, scope: Scope, project: P, limit = 50) => invoke<Hit[]>("wiki_search", { query, scope, project, limit }),
  related: (page: PageRef | null, title: string, text: string, project: P, budget = 1500) =>
    invoke<Snippet[]>("wiki_related", { page, title, text, project, budget }),
  contextPreview: (query: string, project: P, budget: number, allow: string[], cloud: boolean) =>
    invoke<Snippet[]>("wiki_context_preview", { query, project, budget, allow, cloud }),
  checks: (source: string | null, project: P) => invoke<Checks>("wiki_checks", { source, project }),
  graph: (filter: GraphFilter, project: P) => invoke<Graph>("wiki_graph", { filter, project }),

  // editing
  templates: (project: P) => invoke<TemplateInfo[]>("wiki_templates", { project }),
  createPage: (source: string, title: string, template: string | null, folder: string | null, dryRun: boolean) =>
    invoke<Created>("wiki_create_page", { source, title, template, folder, dryRun }),
  renamePreview: (req: RenameRequest) => invoke<Plan>("wiki_rename_preview", { req }),
  renameApply: (req: RenameRequest, fingerprint: string) => invoke<Applied>("wiki_rename_apply", { req, fingerprint }),
  promotePreview: (req: PromoteRequest) => invoke<Plan>("wiki_promote_preview", { req }),
  promoteApply: (req: PromoteRequest, fingerprint: string) => invoke<Applied>("wiki_promote_apply", { req, fingerprint }),
  indexPage: (source: string, kind: IndexKind, path: string | null, write: boolean) =>
    invoke<Generated>("wiki_index_page", { source, kind, path, write }),
  insertToc: (source: string, path: string, write: boolean) => invoke<Generated>("wiki_insert_toc", { source, path, write }),
  exportSite: (source: string, outDir: string, project: P) => invoke<ExportReport>("wiki_export_site", { source, outDir, project }),

  // GitHub wiki sync (through the VCS layer)
  gitStatus: (source: string) => invoke<GitWikiStatus>("wiki_git_status", { source }),
  gitConnect: (dir: string, url: string, name: string | null) => invoke<Source>("wiki_git_connect", { dir, url, name }),
  gitPull: (source: string) => invoke<string>("wiki_git_pull", { source }),
  gitPush: (source: string, message: string) => invoke<string>("wiki_git_push", { source, message }),

  // offline ZIM viewer
  zimInfo: (source: string) => invoke<ZimInfo>("zim_info", { source }),
  zimSearch: (source: string, query: string, limit = 30) => invoke<TitleHit[]>("zim_search", { source, query, limit }),
  zimArticle: (source: string, path: string) => invoke<ZimArticle>("zim_article", { source, path }),
  zimMarkdown: (source: string, path: string) => invoke<Generated>("zim_markdown", { source, path }),
};

/** Stable id for a page, used as a key in lists and the graph. */
export const pageId = (r: PageRef): string => `${r.source}:${r.path}`;
