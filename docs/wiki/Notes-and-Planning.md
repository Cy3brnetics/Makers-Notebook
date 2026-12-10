# Notes and planning

## Markdown notes

Markdown files open **rendered**. Double-click any text to edit it in place; `Esc` or `Ctrl+E` goes back to the rendered view. The header switches between **Read**, **Edit** and **Split**. To start in source mode instead, change the default in Settings.

- **Task boxes** (`- [ ]`) can be ticked in the rendered view, and the file is updated.
- **Wiki links** (`[[wiring]]`) open the note, or offer to create it.
- **Tables, code blocks, images and footnotes** render as you'd expect.
- **Autosave** writes after a short pause (adjustable, or off), and when you leave the editor.
- **Local history:** every save is a version. **History** in the editor header shows a diff for any version and can restore it.

![Rendered note](../images/notes.png)

## Executable notes

Any fenced code block marked `{run}` becomes a cell with a **▶ Run** button in the rendered note:

````markdown
---
caps: [fs.read]
---

```python {run}
rows = open('notes/readings.csv').read().splitlines()[1:]
print(len(rows), 'readings')
```
````

- **Languages:** `python`, `bash`, `js`, `lua` and `http` (a request: `POST http://…`, headers, a blank line, the body).
- **Output** appears under the cell and is saved in the note, so it shows in version control.
- **State:** variables carry over between cells of the same note until you **Restart kernels**.
- **Running:** `Shift+Enter` in the source runs the cell under the cursor. The note's menu has **Run all cells**, **Clear outputs**, **Restart kernels** and **Forget capability approval**.
- **Options:** `{run id=load timeout=120}` names a cell and gives it up to 120 s (the default is 30).

To send a result from a cell named `reading`, declare `deps=reading` on the HTTP cell and use `{{inputs.reading}}` as the entire body. The runner encodes the value as JSON. Run the source cell first, or choose **Run all cells** to execute dependencies in order. The request requires the note’s `net` capability.

Other cells receive the same values too: Python, JavaScript, TypeScript and Lua cells get an `inputs` table/object (`inputs.reading`), and bash cells get `$INPUTS` (the JSON) plus one `$INPUT_READING` variable per dependency (text values unquoted).

**What cells may do.** A note lists capabilities in its front matter, and you approve the list once on each device; changing it asks again.

| Capability | Allows |
| :--- | :--- |
| `fs.read` | reading project files (mounted read-only) |
| `fs.write` | changing project files. `.maker/` and `.git`/`.hg`/`.jj`/`.svn` stay read-only, but build scripts can be changed, so grant it only to notes you trust. |
| `net` | network access (needed by `http` cells) |
| `shell` | running `bash` cells |

- **Python and bash** run inside a bubblewrap sandbox with an empty home and no network unless granted. Install `bubblewrap` (`bwrap`); without it these cells don't run.
- **JavaScript and Lua** run built into the app with no file or network access at all, with memory and time limits.
- **Hardware:** notebook cells can never be granted serial writes, power-supply control or printer commands.
- **The panic switch** (`Ctrl+Alt+Shift+K`) stops every running cell.

## Kanban boards and mind maps

Any Markdown file with `##` headings and task lists can be shown as a **Board** or a **Map** (buttons in the editor header). Both views write their changes back to the Markdown, so the file stays the source of truth.

| Board | Map |
| :---: | :---: |
| ![Kanban](../images/kanban.png) | ![Mind map](../images/mindmap.png) |

Card metadata comes from plain text in the task line: `@2026-11-20` (due date), `#tag`, and `!1` / `!2` / `!3` (priority). Mind maps export to SVG, PNG and PDF.

## Tasks and calendar

- **All tasks** (`Ctrl+K T`) collects every checkbox from every note in the project, with filters for tag, due date and status.
- **Calendar** (`Ctrl+K C`) has month, week, day, agenda and timeline views of dated tasks and spans. It also covers **maintenance reminders** (lubricate rails every 200 h, dry filament every 2 weeks…), two-way **CalDAV** sync, `.ics` export, and **triggers** that run an action at a time. Triggers can notify or run a build; they can never switch hardware (see [Safety](Safety.md)).

![Calendar](../images/tasks-calendar.png)

## Templates and reports

**Templates** (`Ctrl+K R`) render Jinja-style templates (MiniJinja) with variables, prompts, file includes and the project's BOM. They're useful for test reports, changelogs and README boilerplate. The playground shows the output live before you save it.

## Cleanup workbench

`Ctrl+K B` opens a toolbox for text and data:
- formatters (clang-format, rustfmt, ruff, shfmt when installed);
- ANSI stripping, line sorting and de-duplication, case conversion;
- Base64/hex/URL encoding, radix conversion;
- hashes (MD5, SHA-256, CRC32, BLAKE3);
- a live regex tester.

**Clean…** in any editor sends the selection there.

## Encrypted notes

**Encrypt…** in the editor header turns a note into an encrypted file (ChaCha20-Poly1305, with the key wrapped by your passphrase and a printable recovery key). It's decrypted only in memory. Encrypted notes are never indexed, never kept in local history, and never sent to AI. See [Storage and security](Storage-and-Security.md).
