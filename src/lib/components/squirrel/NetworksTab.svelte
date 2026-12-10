<script lang="ts">
  // Networks: users and subnets; create; remove (refused for built-in or in-use networks).
  import { sq } from "../../squirrel/api";
  import { squirrel } from "../../squirrel/store.svelte";
  import { filterRows } from "../../squirrel/table";
  import { ago } from "../../squirrel/format";
  import type { NetworkRow } from "../../squirrel/types";
  import { errorText, toast } from "../../state.svelte";

  let { rows, reload }: { rows: NetworkRow[]; reload: () => void } = $props();
  let filter = $state("");
  let newName = $state("");
  let internal = $state(false);
  const host = $derived(squirrel.host);
  const view = $derived(filterRows(rows, filter, ["name", "driver", "compose_project"]));

  async function create(): Promise<void> {
    try {
      await sq.networkCreate(host, newName.trim(), internal);
      newName = "";
      reload();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function remove(n: NetworkRow): Promise<void> {
    const c = await squirrel.confirm({ host, action: "network.remove", target: n.name, title: `Remove network ${n.name}?` });
    if (!c) return;
    try {
      await sq.networkRemove(host, n.name, c.token);
      toast(`Removed ${n.name}`, "ok", 2500);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
    reload();
  }
</script>

<div class="wrap">
  <div class="sq-toolbar">
    <input type="search" placeholder="Filter" bind:value={filter} aria-label="Filter networks" style="flex:1" />
    <form class="row" onsubmit={(e) => (e.preventDefault(), create())}>
      <input type="text" class="mono" placeholder="new-network" bind:value={newName} aria-label="New network name" />
      <label class="small"><input type="checkbox" bind:checked={internal} /> internal</label>
      <button disabled={squirrel.readOnly || !newName.trim()}>Create</button>
    </form>
  </div>
  <div class="scroll">
    <table class="sq-t">
      <thead><tr><th>Name</th><th>Driver</th><th>Subnets</th><th>Used by</th><th>Created</th><th></th></tr></thead>
      <tbody>
        {#each view as n (n.id)}
          <tr>
            <td class="mono small">{n.name}{#if n.builtin} <span class="sq-badge">built-in</span>{/if}{#if n.internal} <span class="sq-badge">internal</span>{/if}</td>
            <td class="small">{n.driver}</td>
            <td class="mono small">{n.subnets.join(", ")}</td>
            <td class="small">{n.users.join(", ") || "—"}</td>
            <td class="small">{ago(n.created)}</td>
            <td><button class="ghost" disabled={squirrel.readOnly || n.builtin || n.users.length > 0} onclick={() => remove(n)} title={n.builtin ? "Built-in" : n.users.length ? "In use" : "Remove (confirm)"}>🗑</button></td>
          </tr>
        {:else}<tr><td colspan="6" class="faint">No networks.</td></tr>{/each}
      </tbody>
    </table>
  </div>
</div>

<style>
  .wrap {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .scroll {
    flex: 1;
    overflow: auto;
  }
  .row {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .small {
    font-size: 11px;
  }
</style>
