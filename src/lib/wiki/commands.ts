// Command palette entries for the Wiki column. The lead registers these in
// the palette; each opens the Wiki column on a tab (see WikiColumn's `tab`
// prop) or acts on the open note. Every Ctrl+K letter is taken, so these use Ctrl+Alt
// (free in src/lib/keymap.ts; Ctrl+Alt+T is avoided because desktops use it).

export type WikiTab = "pages" | "search" | "graph" | "health" | "sources" | "offline" | "context";

export interface WikiCommand {
  id: string;
  title: string;
  /** Suggested chord (the lead may remap). */
  key: string;
  /** Tab the Wiki column opens on. */
  tab: WikiTab;
  /** Extra action on open, handled by WikiColumn (`action` prop). */
  action?: "rename" | "promote" | "new-page" | "toc" | "related";
}

export const WIKI_COMMANDS: WikiCommand[] = [
  { id: "wiki.open", title: "Wiki: open", key: "Ctrl+Alt+W", tab: "pages" },
  { id: "wiki.search", title: "Wiki: search across projects", key: "Ctrl+Shift+F", tab: "search" },
  { id: "wiki.graph", title: "Wiki: graph view", key: "Ctrl+Alt+G", tab: "graph" },
  { id: "wiki.health", title: "Wiki: health checks (broken links, orphans, duplicates)", key: "Ctrl+Alt+H", tab: "health" },
  { id: "wiki.sources", title: "Wiki: sources (add project wiki, folder, ZIM)", key: "Ctrl+Alt+S", tab: "sources" },
  { id: "wiki.offline", title: "Wiki: offline archives (ZIM)", key: "Ctrl+Alt+O", tab: "offline" },
  { id: "wiki.context", title: "Wiki: AI context sources for this project", key: "Ctrl+Alt+C", tab: "context" },
  { id: "wiki.related", title: "Wiki: related across projects (for the open note)", key: "Ctrl+Alt+R", tab: "pages", action: "related" },
  { id: "wiki.new", title: "Wiki: new page from template", key: "Ctrl+Alt+N", tab: "pages", action: "new-page" },
  { id: "wiki.rename", title: "Wiki: rename page and update links", key: "Shift+F2", tab: "pages", action: "rename" },
  { id: "wiki.promote", title: "Wiki: promote page to a shared wiki", key: "Ctrl+Alt+P", tab: "pages", action: "promote" },
  { id: "wiki.toc", title: "Wiki: insert table of contents", key: "Ctrl+Alt+I", tab: "pages", action: "toc" },
];
