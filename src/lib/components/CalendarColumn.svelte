<script lang="ts">
  import { onMount } from "svelte";
  import { api, type CalEntry, type CalendarMonth } from "../api";
  import { invoke } from "@tauri-apps/api/core";
  import { app, errorText, openFile, toast , closeColumn } from "../state.svelte";

  let { index }: { index: number } = $props();

  const now = new Date();
  let year = $state(now.getFullYear());
  let month = $state(now.getMonth() + 1);
  let view = $state<"month" | "week" | "day" | "agenda" | "timeline" | "sync" | "triggers">("month");
  /** YYYY-MM-DD in local time (toISOString would give the UTC date). */
  const ymd = (x: Date): string => `${x.getFullYear()}-${String(x.getMonth() + 1).padStart(2, "0")}-${String(x.getDate()).padStart(2, "0")}`;
  let dayDate = $state(ymd(new Date()));
  let weekIdx = $state(0);
  let data = $state<CalendarMonth | null>(null);
  let loading = $state(false);

  const monthName = $derived(new Date(year, month - 1, 1).toLocaleString(undefined, { month: "long", year: "numeric" }));
  const byDate = $derived.by(() => {
    const m = new Map<string, CalEntry[]>();
    for (const e of data?.entries ?? []) m.set(e.date, [...(m.get(e.date) ?? []), e]);
    return m;
  });
  const dated = $derived((data?.entries ?? []).filter((e) => e.source.type === "task").sort((a, b) => a.date.localeCompare(b.date)));
  /** Entries on a day, including spans that cover it. */
  const onDay = (d: string): CalEntry[] => (data?.entries ?? []).filter((e) => e.date === d || (!!e.start && e.start <= d && d <= e.date));
  const addDays = (d: string, n: number): string => {
    const x = new Date(d + "T12:00");
    x.setDate(x.getDate() + n);
    return ymd(x);
  };
  const daysBetween = (a: string, b: string): number => Math.round((Date.parse(b + "T12:00") - Date.parse(a + "T12:00")) / 86_400_000);

  /** Write a change back into the task's Markdown line. */
  async function editTask(e: CalEntry, edit: { due?: string | null; start?: string | null; done?: boolean }): Promise<void> {
    if (e.source.type !== "task") return;
    try {
      await invoke("task_edit", { file: e.source.file, line: e.source.line, edit });
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: e.source.file, from: "calendar" } }));
      await load();
    } catch (err) {
      toast(errorText(err), "error", 6000);
    }
  }

  /** Drop a task on a day: move its due date (and its start, keeping the span length). */
  function moveTo(e: CalEntry, d: string): void {
    if (e.date === d) return;
    const delta = daysBetween(e.date, d);
    void editTask(e, e.start ? { due: d, start: addDays(e.start, delta) } : { due: d });
  }
  let dragging: CalEntry | null = null;

  // ---- CalDAV
  let dav = $state<{ url: string; user: string; items: number; last_sync: string | null } | null>(null);
  let davUrl = $state("");
  let davUser = $state("");
  let davPass = $state("");
  let davRemember = $state(false);
  let davReport = $state<{ uploaded: number; updated_locally: string[]; inbox: number; conflicts: string[]; errors: string[] } | null>(null);
  let davBusy = $state(false);
  async function loadDav(): Promise<void> {
    dav = await invoke<typeof dav>("caldav_status").catch(() => null);
    davUrl = dav?.url ?? "";
    davUser = dav?.user ?? "";
  }
  async function syncDav(): Promise<void> {
    davBusy = true;
    try {
      await invoke("caldav_configure", { url: davUrl, user: davUser });
      await loadDav();
      if (davRemember && davPass) await invoke("keychain_set", { name: `caldav:${dav?.url}`, secret: davPass });
      davReport = await invoke("caldav_sync", { password: davPass || null });
      davPass = "";
      await Promise.all([loadDav(), load()]);
      toast("Calendar synced", "ok");
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      davBusy = false;
    }
  }

  // ---- triggers
  type When = { type: "daily"; time: string; weekdays: number[] } | { type: "interval"; minutes: number } | { type: "event"; topic: string; glob: string | null };
  type Action = { type: "compile" } | { type: "snapshot" } | { type: "commit_all"; message: string } | { type: "notify"; text: string };
  type Trigger = { id: string; name: string; when: When; action: Action; enabled: boolean };
  let triggers = $state<Trigger[]>([]);
  let tlog = $state<{ ts: string; name: string; cause: string; ok: boolean; result: string }[]>([]);
  let nt = $state({ name: "", when: "daily", time: "02:00", minutes: 60, topic: "on_file_save", glob: "", action: "snapshot", message: "auto snapshot {date}", text: "" });
  async function loadTriggers(): Promise<void> {
    const r = await invoke<{ triggers: Trigger[]; log: typeof tlog }>("triggers_get").catch(() => ({ triggers: [], log: [] }));
    triggers = r.triggers;
    tlog = r.log;
  }
  async function saveTriggers(list: Trigger[]): Promise<void> {
    try {
      await invoke("triggers_save", { file: { triggers: list } });
      await loadTriggers();
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }
  function addTrigger(): void {
    const when: When = nt.when === "daily" ? { type: "daily", time: nt.time, weekdays: [] } : nt.when === "interval" ? { type: "interval", minutes: Number(nt.minutes) } : { type: "event", topic: nt.topic, glob: nt.glob || null };
    const action: Action = nt.action === "commit_all" ? { type: "commit_all", message: nt.message } : nt.action === "notify" ? { type: "notify", text: nt.text || nt.name } : { type: nt.action as "compile" | "snapshot" };
    void saveTriggers([...$state.snapshot(triggers), { id: `t${Date.now().toString(36)}`, name: nt.name.trim() || nt.action, when, action, enabled: true }]);
    nt.name = "";
  }
  async function runNow(id: string): Promise<void> {
    try {
      toast(await invoke<string>("trigger_run", { id }), "ok");
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
    await loadTriggers();
  }
  const describe = (t: Trigger): string =>
    (t.when.type === "daily" ? `daily at ${t.when.time}` : t.when.type === "interval" ? `every ${t.when.minutes} min` : `on ${t.when.topic}${t.when.glob ? ` (${t.when.glob})` : ""}`) +
    " → " +
    (t.action.type === "commit_all" ? `commit all routes: "${t.action.message}"` : t.action.type === "notify" ? `notify: ${t.action.text}` : t.action.type);

  const timeline = $derived.by(() => {
    // One lane per file; tasks with a start date are bars, the rest milestones.
    if (!dated.length || !data) return null;
    const t0 = Date.parse(data.weeks[0][0]);
    const t1 = Date.parse(data.weeks[data.weeks.length - 1][6]);
    const lanes = new Map<string, CalEntry[]>();
    for (const e of dated) {
      const f = e.source.type === "task" ? e.source.file : "";
      lanes.set(f, [...(lanes.get(f) ?? []), e]);
    }
    const pos = (d: string) => ((Date.parse(d) - t0) / Math.max(1, t1 - t0)) * 100;
    return { lanes: [...lanes.entries()], pos, today: pos(data.today) };
  });

  async function load(): Promise<void> {
    loading = true;
    try {
      data = await api.calendarMonth(year, month);
      const i = data.weeks.findIndex((w) => w.includes(data!.today));
      weekIdx = i >= 0 ? i : 0;
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      loading = false;
    }
  }

  function shift(delta: number): void {
    const d = new Date(year, month - 1 + delta, 1);
    year = d.getFullYear();
    month = d.getMonth() + 1;
    void load();
  }

  function open(e: CalEntry): void {
    if (e.source.type === "task") openFile(e.source.file, { line: e.source.line + 1, column: 1 });
  }

  async function done(id: string): Promise<void> {
    try {
      await api.maintenanceDone(id);
      toast("Marked done", "ok", 1500);
      await load();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function exportIcs(): Promise<void> {
    try {
      toast(`Wrote ${await api.exportIcs()}`, "ok");
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const inMonth = (d: string) => Number(d.slice(5, 7)) === month;
  const day = (d: string) => Number(d.slice(8, 10));

  onMount(() => {
    void load();
    void loadDav();
    void loadTriggers();
    window.addEventListener("mn:calendar-refresh", load);
    return () => window.removeEventListener("mn:calendar-refresh", load);
  });
</script>

<section class="col" onfocusin={() => (app.focused = index)} style="--col-w: 760px">
  <header>
    <span class="name">Calendar</span>
    <button class="ghost" onclick={() => shift(-1)} aria-label="Previous month">‹</button>
    <span>{monthName}</span>
    <button class="ghost" onclick={() => shift(1)} aria-label="Next month">›</button>
    <button class="ghost" onclick={() => { year = now.getFullYear(); month = now.getMonth() + 1; void load(); }}>Today</button>
    <span class="spacer"></span>
    {#each ["month", "week", "day", "agenda", "timeline", "sync", "triggers"] as const as v (v)}
      <button class="ghost" class:on={view === v} onclick={() => (view = v)}>{v}</button>
    {/each}
    <button class="ghost" onclick={exportIcs} title="Export dated tasks to calendar.ics">.ics</button>
    <button class="ghost" onclick={load} title="Rescan">⟳</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  <div class="col-body">
    {#if loading && !data}<p class="faint">Loading…</p>{/if}
    {#if data}
      {#if data.overdue.length}
        <div class="notice err">{data.overdue.length} overdue: {data.overdue.slice(0, 4).map((e) => e.title).join(", ")}{data.overdue.length > 4 ? "…" : ""}</div>
      {/if}
      {#if data.import_warnings?.length}
        <details class="notice warn">
          <summary>calendar-import.ics: {data.import_warnings.length} item{data.import_warnings.length === 1 ? "" : "s"} not read exactly</summary>
          <ul>{#each data.import_warnings as w, i (i)}<li>{w}</li>{/each}</ul>
        </details>
      {/if}

      {#if view === "month"}
        <div class="grid">
          {#each ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] as d (d)}<div class="dow faint">{d}</div>{/each}
          {#each data.weeks.flat() as d (d)}
            <div class="cell" class:out={!inMonth(d)} class:today={d === data.today} role="gridcell" tabindex="-1" ondragover={(ev) => ev.preventDefault()} ondrop={(ev) => { ev.preventDefault(); if (dragging) moveTo(dragging, d); dragging = null; }}>
              <button class="num ghost" onclick={() => { dayDate = d; view = "day"; }} title="Day view">{day(d)}</button>
              {#each onDay(d) as e, i (i)}
                <button
                  class="ev"
                  class:done={e.done}
                  class:span={!!e.start}
                  class:maint={e.source.type === "maintenance"}
                  class:imp={e.source.type === "imported"}
                  draggable={e.source.type === "task"}
                  ondragstart={() => (dragging = e)}
                  onclick={() => open(e)}
                  title="{e.title}{e.start ? ` (${e.start} → ${e.date})` : ''}{e.source.type === 'task' ? ' · drag to another day to reschedule' : ''}">{e.title}</button>
              {/each}
            </div>
          {/each}
        </div>
      {:else if view === "week"}
        <div class="weeknav">
          <button class="ghost" disabled={weekIdx === 0} onclick={() => weekIdx--}>‹ week</button>
          <span class="faint">{data.weeks[weekIdx][0]} – {data.weeks[weekIdx][6]}</span>
          <button class="ghost" disabled={weekIdx >= data.weeks.length - 1} onclick={() => weekIdx++}>week ›</button>
        </div>
        <div class="week">
          {#each data.weeks[weekIdx] as d (d)}
            <div class="wday" class:today={d === data.today}>
              <div class="faint">{new Date(d + "T00:00").toLocaleDateString(undefined, { weekday: "short", day: "numeric" })}</div>
              {#each byDate.get(d) ?? [] as e, i (i)}
                <button class="ev" class:done={e.done} class:maint={e.source.type === "maintenance"} onclick={() => open(e)}>{e.title}</button>
              {/each}
            </div>
          {/each}
        </div>
      {:else if view === "day"}
        <div class="weeknav">
          <button class="ghost" onclick={() => (dayDate = addDays(dayDate, -1))}>‹ day</button>
          <input type="date" bind:value={dayDate} aria-label="Day" />
          <button class="ghost" onclick={() => (dayDate = addDays(dayDate, 1))}>day ›</button>
          <span class="faint">{new Date(dayDate + "T12:00").toLocaleDateString(undefined, { weekday: "long" })}</span>
        </div>
        {#if !dayDate.startsWith(`${year}-${String(month).padStart(2, "0")}`)}
          <button class="ghost" onclick={() => { year = Number(dayDate.slice(0, 4)); month = Number(dayDate.slice(5, 7)); void load(); }}>Load {dayDate.slice(0, 7)}</button>
        {/if}
        {#each onDay(dayDate) as e, i (i)}
          <div class="dayrow" class:done={e.done}>
            {#if e.source.type === "task"}
              <input type="checkbox" checked={e.done} onchange={(ev) => editTask(e, { done: ev.currentTarget.checked })} aria-label="Done: {e.title}" />
            {:else}<span class="faint">•</span>{/if}
            <button class="link grow" onclick={() => open(e)}>{e.title}</button>
            {#if e.start}<span class="faint small">{e.start} → {e.date}</span>{/if}
            {#if e.source.type === "task"}
              <input type="date" value={e.date} onchange={(ev) => moveTo(e, ev.currentTarget.value)} aria-label="Due date of {e.title}" title="Move the due date" />
              <span class="faint mono small">{e.source.file}</span>
            {/if}
          </div>
        {:else}<p class="faint">Nothing on this day.</p>{/each}
      {:else if view === "sync"}
        <h4>CalDAV (two-way)</h4>
        <p class="faint">Dated tasks go to a CalDAV task list (Nextcloud, Radicale, iCloud, Fastmail…). Changes made there (done, due date, start) come back into the Markdown lines; tasks created there land in <code>calendar-inbox.md</code>. Nothing is deleted on either side; when both sides changed, this project's version wins.</p>
        <label class="field"><span>Calendar URL</span><input class="mono" bind:value={davUrl} placeholder="https://cloud.example/remote.php/dav/calendars/me/tasks/" aria-label="CalDAV URL" /></label>
        <label class="field"><span>User</span><input bind:value={davUser} aria-label="CalDAV user" /></label>
        <label class="field"><span>Password</span><input type="password" bind:value={davPass} placeholder="app password (used for this sync)" aria-label="CalDAV password" autocomplete="off" /></label>
        <label class="small"><input type="checkbox" bind:checked={davRemember} /> Remember the password in the OS keychain</label>
        <div class="weeknav"><button class="primary" onclick={syncDav} disabled={davBusy || !davUrl}>{davBusy ? "Syncing…" : "Sync now"}</button>{#if dav?.last_sync}<span class="faint small">last sync {dav.last_sync} · {dav.items} items</span>{/if}</div>
        {#if davReport}
          <p class="small">Uploaded {davReport.uploaded}; updated here: {davReport.updated_locally.join(", ") || "none"}; new in inbox: {davReport.inbox}.</p>
          {#if davReport.conflicts.length}<p class="small amber">Changed on both sides (kept this project's version): {davReport.conflicts.join(", ")}</p>{/if}
          {#each davReport.errors as er (er)}<p class="small bad">{er}</p>{/each}
        {/if}
      {:else if view === "triggers"}
        <h4>Triggers</h4>
        <p class="faint">Run an action on a schedule or when an event fires, while the app is open. Allowed: compile, project snapshot, commit all routes, notification. Flashing and anything that switches power, heaters, motors or relays is never run by a trigger.</p>
        {#each triggers as t, i (t.id)}
          <div class="dayrow">
            <input type="checkbox" checked={t.enabled} onchange={(ev) => { const l = $state.snapshot(triggers); l[i].enabled = ev.currentTarget.checked; void saveTriggers(l); }} aria-label="Enabled: {t.name}" />
            <b>{t.name}</b><span class="faint small grow">{describe(t)}</span>
            <button class="ghost" onclick={() => runNow(t.id)}>Run now</button>
            <button class="ghost" onclick={() => saveTriggers($state.snapshot(triggers).filter((x) => x.id !== t.id))} aria-label="Delete {t.name}">✕</button>
          </div>
        {:else}<p class="faint small">No triggers.</p>{/each}
        <div class="newtrig">
          <input bind:value={nt.name} placeholder="Name" aria-label="Trigger name" />
          <select bind:value={nt.when} aria-label="When">
            <option value="daily">daily at</option><option value="interval">every N minutes</option><option value="event">on event</option>
          </select>
          {#if nt.when === "daily"}<input type="time" bind:value={nt.time} aria-label="Time" />{:else if nt.when === "interval"}<input type="number" min="5" bind:value={nt.minutes} aria-label="Minutes" class="n" />{:else}
            <select bind:value={nt.topic} aria-label="Event">{#each ["on_file_save", "on_vcs_commit", "on_compile_success", "on_compile_error", "on_print_finish", "on_inventory_low_stock"] as tp (tp)}<option value={tp}>{tp}</option>{/each}</select>
            <input bind:value={nt.glob} placeholder="file glob (optional)" aria-label="Glob" />
          {/if}
          <select bind:value={nt.action} aria-label="Action">
            <option value="snapshot">project snapshot</option><option value="compile">compile</option><option value="commit_all">commit all routes</option><option value="notify">notify</option>
          </select>
          {#if nt.action === "commit_all"}<input bind:value={nt.message} aria-label="Commit message" />{/if}
          {#if nt.action === "notify"}<input bind:value={nt.text} placeholder="text ({'{date}'} allowed)" aria-label="Notification text" />{/if}
          <button onclick={addTrigger}>Add</button>
        </div>
        <h4>Recent runs</h4>
        {#each tlog as l, i (i)}<div class="small" class:bad={!l.ok}><span class="faint">{l.ts}</span> {l.name} ({l.cause}): {l.result}</div>{:else}<p class="faint small">None yet.</p>{/each}
      {:else if view === "agenda"}
        {#if !data.agenda.length}<p class="faint">Nothing dated in the next 14 days.</p>{/if}
        {#each data.agenda as a (a.date)}
          <h4 class:today={a.date === data.today}>{new Date(a.date + "T00:00").toLocaleDateString(undefined, { weekday: "long", month: "short", day: "numeric" })}</h4>
          {#each a.entries as e, i (i)}
            <button class="row" class:done={e.done} onclick={() => open(e)}>
              {e.done ? "☑" : "☐"} {e.title}{#if e.priority} <span class="pri">!{e.priority}</span>{/if}
              {#if e.source.type === "task"}<span class="faint mono"> {e.source.file}</span>{/if}
            </button>
          {/each}
        {/each}
      {:else if timeline}
        <div class="tl">
          <div class="axis"><div class="todayline" style:left="{timeline.today}%" title="today"></div></div>
          {#each timeline.lanes as [file, es] (file)}
            <div class="lane">
              <span class="lname mono faint">{file}</span>
              <div class="track">
                {#each es as e, i (i)}
                  {#if e.start}
                    <button class="bar" class:done={e.done} style:left="{Math.max(0, timeline.pos(e.start))}%" style:width="{Math.max(1, timeline.pos(e.date) - Math.max(0, timeline.pos(e.start)))}%" onclick={() => open(e)} title="{e.start} → {e.date} {e.title}">{e.title}</button>
                  {:else}
                    <button class="ms" class:done={e.done} style:left="{timeline.pos(e.date)}%" onclick={() => open(e)} title="{e.date} {e.title}">◆</button>
                  {/if}
                {/each}
              </div>
            </div>
          {/each}
        </div>
        <p class="faint">Tasks with <code>start:2026-11-10 @2026-11-14</code> are bars; tasks with only <code>@date</code> are milestones (◆).</p>
      {:else}
        <p class="faint">No dated tasks in this range. Add <code>@2026-12-01</code> to a <code>- [ ]</code> task.</p>
      {/if}

      <h4>Shop maintenance</h4>
      <p class="faint">From <code>.maker/maintenance.json</code> (defaults until you mark something done). Reminders only; nothing runs automatically.</p>
      {#each data.maintenance as m (m.id)}
        <div class="maint-row">
          <span class="st {m.status}">{m.status === "overdue" ? "overdue" : m.status === "due_soon" ? "due soon" : "ok"}</span>
          <span class="grow">{m.name}</span>
          <span class="faint mono">{m.due} ({m.days_left >= 0 ? `${m.days_left}d` : `${-m.days_left}d late`})</span>
          <button class="ghost" onclick={() => done(m.id)}>Done</button>
        </div>
      {/each}
    {/if}
  </div>
</section>

<style>
  .on {
    color: var(--cyan);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(7, 1fr);
    gap: 2px;
  }
  .dow {
    font-size: 11px;
    text-align: center;
  }
  .cell {
    min-height: 84px;
    background: var(--panel);
    border: 1px solid var(--border);
    padding: 2px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    overflow: hidden;
  }
  .cell.out {
    opacity: 0.45;
  }
  .today {
    border-color: var(--cyan) !important;
    color: var(--cyan);
  }
  .num {
    font-size: 11px;
  }
  .ev {
    min-height: 0;
    font-size: 11px;
    padding: 1px 4px;
    text-align: left;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    background: var(--cyan-dim);
    border: none;
    justify-content: flex-start;
  }
  .ev.maint {
    background: var(--amber-dim);
  }
  .ev.imp {
    background: var(--panel-2);
  }
  .done {
    text-decoration: line-through;
    opacity: 0.6;
  }
  .weeknav {
    display: flex;
    gap: 8px;
    align-items: center;
    margin-bottom: 6px;
  }
  .week {
    display: grid;
    grid-template-columns: repeat(7, 1fr);
    gap: 4px;
  }
  .wday {
    min-height: 240px;
    background: var(--panel);
    border: 1px solid var(--border);
    padding: 4px;
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 12px;
  }
  .row {
    width: 100%;
    justify-content: flex-start;
    text-align: left;
    background: var(--panel);
    margin-bottom: 3px;
  }
  .pri {
    color: var(--amber);
  }
  h4 {
    margin: 14px 0 4px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .tl {
    position: relative;
  }
  .axis {
    position: absolute;
    top: 0;
    bottom: 0;
    left: 160px;
    right: 0;
    pointer-events: none;
  }
  .todayline {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 1px;
    background: var(--cyan);
  }
  .bar {
    position: absolute;
    top: 4px;
    height: 18px;
    min-height: 0;
    padding: 0 4px;
    font-size: 10px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    background: var(--cyan-dim);
    border: 1px solid var(--cyan);
    justify-content: flex-start;
  }
  .ev.span {
    border-left: 3px solid var(--cyan);
  }
  .num.ghost {
    min-height: 0;
    padding: 0 2px;
    align-self: flex-start;
  }
  .dayrow {
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 4px 0;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
  }
  .link {
    background: none;
    border: none;
    text-align: left;
    justify-content: flex-start;
    min-height: 0;
  }
  .newtrig {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
    align-items: center;
    margin-top: 6px;
  }
  .n {
    width: 64px;
  }
  .small {
    font-size: 11px;
  }
  .lane {
    display: flex;
    align-items: center;
    height: 26px;
    border-bottom: 1px solid var(--border);
  }
  .lname {
    width: 160px;
    flex: none;
    font-size: 11px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .track {
    position: relative;
    flex: 1;
    height: 100%;
  }
  .ms {
    position: absolute;
    top: 3px;
    transform: translateX(-50%);
    min-height: 0;
    padding: 0 2px;
    border: none;
    background: transparent;
    color: var(--cyan);
  }
  .maint-row {
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 3px 0;
    font-size: 12px;
  }
  .grow {
    flex: 1;
  }
  .st {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 8px;
    background: var(--panel-2);
  }
  .st.overdue {
    color: var(--red);
  }
  .st.due_soon {
    color: var(--amber);
  }
  .st.ok {
    color: var(--green);
  }
</style>
