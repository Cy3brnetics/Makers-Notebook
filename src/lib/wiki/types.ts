// Types mirroring crates/mn-wiki (serde shapes). Keep in sync with
// crates/mn-wiki/src/{registry,service,search,checks,graph,rename,zim}.rs.

export type SourceKind = "ProjectWiki" | "Vault" | "Zim";
export type Privacy = "Shared" | "ProjectOnly" | "LocalOnly";
export type LinkStyle = "Auto" | "Obsidian" | "Github";

export interface PageRef {
  source: string;
  path: string;
}

export interface Source {
  id: string;
  name: string;
  kind: SourceKind;
  path: string;
  project_root?: string;
  tags: string[];
  enabled: boolean;
  privacy: Privacy;
  allow_writes: boolean;
  link_style: LinkStyle;
  added: number;
}

export interface NewSource {
  kind?: SourceKind | null;
  path: string;
  name?: string | null;
  project_root?: string | null;
  tags?: string[];
  privacy?: Privacy | null;
  allow_writes?: boolean | null;
}

export interface SourcePatch {
  name?: string;
  enabled?: boolean;
  privacy?: Privacy;
  allow_writes?: boolean;
  tags?: string[];
  link_style?: LinkStyle;
  path?: string;
}

export interface SourceHealth {
  id: string;
  name: string;
  kind: SourceKind;
  path: string;
  project_root: string | null;
  enabled: boolean;
  privacy: Privacy;
  allow_writes: boolean;
  github_style: boolean;
  pages: number;
  hidden: number;
  broken: number;
  orphans: number;
  duplicates: number;
  skipped: number;
  last_indexed: number | null;
  error: string | null;
  zim: { title: string; articles: number; fulltext_index: boolean; main_page: string | null } | null;
}

export interface Include {
  project_root: string;
  source: string;
  page: string;
}

export interface TreePage {
  path: string;
  title: string;
  folder: string;
  tags: string[];
  mtime: number;
  links: number;
  backlinks: number;
  hidden: boolean;
}

export interface Tree {
  source: string;
  name: string;
  kind: SourceKind;
  project: string | null;
  project_root: string | null;
  own: boolean;
  github_style: boolean;
  home: string | null;
  sidebar: string | null;
  footer: string | null;
  pages: TreePage[];
}

export interface Heading {
  level: number;
  text: string;
  slug: string;
  line: number;
}

export interface LinkRow {
  source: string;
  path: string;
  title: string;
  line: number;
  context: string;
}

export interface PageView {
  page: PageRef;
  title: string;
  text: string | null;
  hidden_reason: string | null;
  own: boolean;
  project_path: string | null;
  abs_path: string;
  project: string | null;
  project_root: string | null;
  source_name: string;
  tags: string[];
  headings: Heading[];
  backlinks: LinkRow[];
  outlinks: LinkRow[];
  sidebar: string | null;
  footer: string | null;
  mtime: number;
  writable: boolean;
}

export type Resolved =
  | { kind: "page"; page: PageRef; project_path: string | null; heading: string | null }
  | { kind: "zim"; source: string; path: string }
  | { kind: "asset"; abs_path: string; project_path: string | null }
  | { kind: "missing"; source: string | null; name: string; suggested_title: string };

export type Scope = "project" | "all" | string[];

export interface Hit {
  kind: "page" | "zim";
  source: string;
  source_name: string;
  project: string | null;
  path: string;
  title: string;
  heading: string | null;
  line: number | null;
  snippet: string;
  score: number;
  tier: number;
  local_only: boolean;
  tags: string[];
}

export interface Snippet {
  kind: "page" | "zim";
  source: string;
  source_name: string;
  project: string | null;
  page: string;
  title: string;
  heading: string | null;
  text: string;
  tokens: number;
  why: string;
  score: number;
  tier: number;
  local_only: boolean;
}

export interface BrokenLink {
  from: PageRef;
  line: number;
  text: string;
  target: string;
  kind: "wiki" | "markdown" | "reference";
  embed: boolean;
  missing_in: string | null;
  suggestion: PageRef | null;
  suggestion_title: string | null;
}

export interface Checks {
  broken: BrokenLink[];
  orphans: { page: PageRef; title: string }[];
  duplicates: { source: string; reason: "title" | "name"; value: string; pages: PageRef[] }[];
}

export interface GraphFilter {
  sources?: string[];
  tag?: string | null;
  folder?: string | null;
  include_missing?: boolean;
}

export interface GraphNode {
  id: string;
  source: string;
  path: string;
  title: string;
  project: string | null;
  folder: string;
  tags: string[];
  degree: number;
  missing: boolean;
}

export interface Graph {
  nodes: GraphNode[];
  edges: [number, number][];
  sources: [string, string][];
}

export interface TemplateInfo {
  id: string;
  title: string;
  description: string;
  builtin: boolean;
  note_template: boolean;
}

export interface Created {
  page: PageRef;
  text: string;
  abs: string;
  dry_run: boolean;
}

export interface LineChange {
  line: number;
  before: string;
  after: string;
}

export interface FileEdit {
  source: string;
  source_name: string;
  project: string | null;
  path: string;
  allowed: boolean;
  links: number;
  changes: LineChange[];
}

export interface Plan {
  kind: "rename" | "promote";
  moves: { from: PageRef; to: PageRef; stub: string | null }[];
  creates: { at: PageRef; text: string }[];
  edits: FileEdit[];
  blocked: FileEdit[];
  warnings: string[];
  summary: string;
  fingerprint: string;
}

export interface Applied {
  moved: PageRef[];
  created: PageRef[];
  edited: PageRef[];
  skipped: PageRef[];
}

export interface RenameRequest {
  from: PageRef;
  to: PageRef;
  retitle?: boolean;
  leave_stub?: boolean;
}

export interface PromoteRequest {
  page: PageRef;
  dest_source: string;
  folder?: string | null;
  mode?: "move" | "copy";
}

export type IndexKind = "a_to_z" | "tags" | "recent";

export interface Generated {
  path: string;
  text: string;
  written: boolean;
}

export interface ExportReport {
  out_dir: string;
  pages: number;
  assets: number;
  missing_links: number;
  index: string;
}

export interface GitWikiStatus {
  is_repo: boolean;
  remote: string | null;
  branch: string | null;
  changes: number;
  looks_like_github_wiki: boolean;
}

export interface TitleHit {
  path: string;
  title: string;
  redirect: boolean;
}

export interface ZimInfo {
  path: string;
  title: string;
  description: string;
  language: string;
  creator: string;
  publisher: string;
  date: string;
  main_page: string | null;
  article_count: number;
  has_fulltext_index: boolean;
  has_title_index: boolean;
  search: string;
  compression: string[];
}

export interface ZimArticle {
  source: string;
  path: string;
  title: string;
  html: string;
  redirected_from: string | null;
  internal_links: number;
  images: number;
  images_inlined: number;
}
