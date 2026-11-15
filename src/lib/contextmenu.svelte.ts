// One context menu for the whole app. A component builds the items for what
// was right-clicked (and what the user is doing: selection, mode, VCS state)
// and calls `showMenu`. Items with `children` open a submenu.

export interface MenuItem {
  label: string;
  action?: () => unknown;
  shortcut?: string;
  disabled?: boolean;
  danger?: boolean;
  checked?: boolean;
  children?: MenuItem[];
}
export type MenuEntry = MenuItem | "separator";
/** What item builders return: falsy entries are dropped by `tidy`. */
export type MenuInput = MenuEntry | null | undefined | false | "";

export const menu = $state({ open: false, x: 0, y: 0, items: [] as MenuEntry[] });

/** Drop leading/trailing/double separators and empty submenus. */
export function tidy(items: MenuInput[]): MenuEntry[] {
  const out: MenuEntry[] = [];
  for (const it of items) {
    if (!it) continue;
    if (it === "separator") {
      if (out.length && out[out.length - 1] !== "separator") out.push(it);
      continue;
    }
    if (it.children && !it.children.length) continue;
    out.push(it);
  }
  while (out[out.length - 1] === "separator") out.pop();
  return out;
}

export function showMenu(e: MouseEvent, items: MenuInput[]): void {
  e.preventDefault();
  e.stopPropagation();
  const list = tidy(items);
  if (!list.length) return;
  menu.items = list;
  menu.x = e.clientX;
  menu.y = e.clientY;
  menu.open = true;
}

export function closeMenu(): void {
  menu.open = false;
}

export async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const t = document.createElement("textarea");
    t.value = text;
    document.body.appendChild(t);
    t.select();
    document.execCommand("copy");
    t.remove();
  }
}

/** Cut / copy / paste / select all for a text field. */
export function fieldItems(el: HTMLInputElement | HTMLTextAreaElement): MenuEntry[] {
  const sel = (el.selectionEnd ?? 0) > (el.selectionStart ?? 0);
  const ro = el.readOnly || el.disabled;
  const selected = () => el.value.slice(el.selectionStart ?? 0, el.selectionEnd ?? 0);
  const insert = (text: string) => {
    el.focus();
    el.setRangeText(text, el.selectionStart ?? 0, el.selectionEnd ?? 0, "end");
    el.dispatchEvent(new Event("input", { bubbles: true }));
  };
  return [
    { label: "Cut", shortcut: "Ctrl+X", disabled: !sel || ro, action: async () => (await copyText(selected()), insert("")) },
    { label: "Copy", shortcut: "Ctrl+C", disabled: !sel, action: () => copyText(selected()) },
    { label: "Paste", shortcut: "Ctrl+V", disabled: ro, action: async () => insert(await navigator.clipboard.readText().catch(() => "")) },
    "separator",
    { label: "Select all", shortcut: "Ctrl+A", action: () => (el.focus(), el.select()) },
  ];
}
