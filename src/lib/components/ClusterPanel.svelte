<script lang="ts">
  import { ai, refreshStatus } from "../ai.svelte";
  import { api, type HostProfile, type KeyInfo } from "../api";
  import {
    clusterApi,
    DEFAULT_SSH_KEY_PATH,
    formatCopySizeWarning,
    formatLeaseCountdown,
    formatPlanLines,
    formatProbeSummary,
    leaseSelectorValue,
    nodeChatModelRef,
    onClusterStatus,
    reconnectNeed,
    nodeFit,
    nodeFitLabel,
    type ClusterNodeView,
    type Plan,
  } from "../clusterapi";
  import {
    formatBytes,
    progressPercent,
    type CatalogModel,
    type InstalledModel,
  } from "../engineapi";
  import { invoke } from "@tauri-apps/api/core";
  import { errorText, openSingleton, toast } from "../state.svelte";
  import FleetPanel from "./FleetPanel.svelte";

  let {
    localInstalled = [],
    catalog = [],
  }: {
    localInstalled?: InstalledModel[];
    catalog?: CatalogModel[];
  } = $props();

  let nodes = $state<ClusterNodeView[]>([]);
  let hosts = $state<HostProfile[]>([]);
  let vaultKeys = $state<KeyInfo[]>([]);
  let vaultUnlocked = $state(false);
  let busyNode = $state<Record<string, string>>({});
  let error = $state<string | null>(null);
  let nowMs = $state(Date.now());

  // Add-node form state
  let showAddForm = $state(false);
  let hostMode = $state<"existing" | "new">("new");
  let selectedHostId = $state("");
  let nodeName = $state("");
  let hostAddr = $state("");
  let hostPort = $state(22);
  let hostUser = $state("");
  let authMode = $state<"key_file" | "vault_key" | "password">("key_file");
  let selectedKeyId = $state("");
  let keyFilePath = $state(DEFAULT_SSH_KEY_PATH);
  let keyPassphrase = $state("");
  let oneTimePassword = $state("");
  let addingNode = $state(false);

  // Per-node transient UI state (plan confirmations, copy size warnings, passphrases, model inputs)
  let pendingPlan = $state<
    Record<
      string,
      {
        kind: "install" | "vpn_up" | "vpn_down" | "uninstall";
        plan: Plan;
        hubEndpoint?: string;
      }
    >
  >({});
  let pendingCopy = $state<Record<string, { modelId: string; bytes: number }>>({});
  let pullSelection = $state<Record<string, string>>({});
  let copySelection = $state<Record<string, string>>({});
  let nodePassphrase = $state<Record<string, string>>({});
  let hubEndpoints = $state<Record<string, string>>({});

  async function loadCluster(): Promise<void> {
    try {
      const [nList, hList, vStat] = await Promise.all([
        clusterApi.nodes().catch(() => [] as ClusterNodeView[]),
        api.hostsList().catch(() => [] as HostProfile[]),
        api.vaultStatus().catch(() => ({ exists: false, unlocked: false })),
      ]);
      nodes = nList;
      hosts = hList;
      vaultUnlocked = vStat.unlocked;
      if (vStat.unlocked) {
        const vk = await api.vaultKeys().catch(() => ({ keys: [] as KeyInfo[] }));
        vaultKeys = vk.keys;
        if (!selectedKeyId && vk.keys.length > 0) {
          selectedKeyId = vk.keys[0].id;
        }
      }
      if (!selectedHostId && hList.length > 0) {
        selectedHostId = hList[0].id;
      }
    } catch (e) {
      error = errorText(e);
    }
  }

  let vaultPass = $state("");

  /** The catalog model to preselect for a node: the largest that fits its GPU, else the smallest that runs at all. */
  function defaultPull(node: ClusterNodeView): string {
    const gpu = catalog.filter((c) => nodeFit(c.bytes, node.probe) === "gpu").sort((a, b) => b.bytes - a.bytes);
    if (gpu.length) return gpu[0].id;
    const any = catalog.filter((c) => nodeFit(c.bytes, node.probe) !== "too_big").sort((a, b) => a.bytes - b.bytes);
    return any[0]?.id ?? catalog[0]?.id ?? "";
  }
  let autoReconnected = false;

  /** Reconnect one node now (fresh SSH, restart the agent if needed, no backoff wait). */
  async function reconnect(node: ClusterNodeView, quiet = false): Promise<void> {
    setNodeBusy(node.id, "Reconnecting…");
    try {
      const pass = nodePassphrase[node.id] || null;
      const view = await clusterApi.reconnect(node.id, pass);
      if (pass) {
        const next = { ...nodePassphrase };
        delete next[node.id];
        nodePassphrase = next;
      }
      upsertNodeView(view);
      if (view.online) {
        error = null;
        toast(`${view.name} is back online`, "ok", 2500);
      } else if (!quiet) {
        toast(view.last_error ?? `${view.name} is still offline`, "error", 6000);
      }
    } catch (e) {
      if (!quiet) toast(errorText(e), "error", 6000);
    } finally {
      setNodeBusy(node.id, null);
    }
  }

  /** Unlock the key vault, then reconnect every node that was waiting on it. */
  async function unlockVaultAndReconnect(): Promise<void> {
    if (!vaultPass) return;
    try {
      await api.vaultOpen(vaultPass, false);
    } catch (e) {
      toast(errorText(e), "error", 6000);
      return;
    }
    vaultPass = "";
    await loadCluster();
    const waiting = nodes.filter((n) => reconnectNeed(n, vaultUnlocked) === "reconnect");
    await Promise.all(waiting.map((n) => reconnect(n, true)));
  }

  $effect(() => {
    void loadCluster().then(async () => {
      if (autoReconnected) return;
      autoReconnected = true;
      // Nodes waiting on a locked vault: use the passphrase remembered in the OS keychain, if any.
      if (!vaultUnlocked && nodes.some((n) => reconnectNeed(n, false) === "vault")) {
        const opened = await invoke<boolean>("vault_open_keychain").catch(() => false);
        if (!opened) return;
        await loadCluster();
      }
      if (!vaultUnlocked) return;
      // The vault may have been unlocked elsewhere while a node sat in its retry backoff.
      for (const n of nodes) {
        if (reconnectNeed(n, true) && /key vault is locked/i.test(n.last_error ?? "")) void reconnect(n, true);
      }
    });
    const unStatus = onClusterStatus((updated) => {
      nodes = updated;
    });
    const timer = setInterval(() => {
      nowMs = Date.now();
    }, 5000);
    return () => {
      void unStatus.then((f) => f());
      clearInterval(timer);
    };
  });

  function setNodeBusy(nodeId: string, label: string | null): void {
    if (label) {
      busyNode = { ...busyNode, [nodeId]: label };
    } else {
      const next = { ...busyNode };
      delete next[nodeId];
      busyNode = next;
    }
  }

  function upsertNodeView(view: ClusterNodeView): void {
    const idx = nodes.findIndex((n) => n.id === view.id);
    if (idx >= 0) {
      nodes = nodes.map((n, i) => (i === idx ? view : n));
    } else {
      nodes = [...nodes, view];
    }
  }

  async function submitAddNode(): Promise<void> {
    if (addingNode) return;
    addingNode = true;
    error = null;
    try {
      const view = await clusterApi.add({
        name: nodeName.trim() || null,
        host_profile_id: hostMode === "existing" ? selectedHostId || null : null,
        host: hostMode === "new" ? hostAddr.trim() : null,
        port: hostMode === "new" ? Number(hostPort) || 22 : null,
        user: hostMode === "new" ? hostUser.trim() : null,
        key_id: authMode === "vault_key" ? selectedKeyId || null : null,
        key_path: authMode === "key_file" ? keyFilePath.trim() || DEFAULT_SSH_KEY_PATH : null,
        key_passphrase:
          authMode === "key_file" && keyPassphrase ? keyPassphrase : null,
        password:
          authMode === "password" || oneTimePassword
            ? oneTimePassword || null
            : null,
      });
      upsertNodeView(view);
      keyPassphrase = "";
      oneTimePassword = "";
      showAddForm = false;
      hosts = await api.hostsList().catch(() => hosts);
      toast(`Added node ${view.name}`, "ok");
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
      await loadCluster();
    } finally {
      addingNode = false;
    }
  }

  async function probeNode(
    node: ClusterNodeView,
    acceptFp?: string | null,
  ): Promise<void> {
    error = null;
    setNodeBusy(node.id, "Probing…");
    try {
      const pass = nodePassphrase[node.id] || null;
      const view = await clusterApi.probe(node.id, pass, acceptFp ?? null);
      if (pass) {
        const next = { ...nodePassphrase };
        delete next[node.id];
        nodePassphrase = next;
      }
      upsertNodeView(view);
      toast(
        view.probe?.supported
          ? `Probed ${view.name}: supported`
          : `Probed ${view.name}: unsupported`,
        view.probe?.supported ? "ok" : "info",
      );
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
      await loadCluster();
    } finally {
      setNodeBusy(node.id, null);
    }
  }

  async function requestInstallPlan(node: ClusterNodeView): Promise<void> {
    error = null;
    try {
      const plan =
        node.install_plan ?? (await clusterApi.plan(node.id, "install"));
      pendingPlan = {
        ...pendingPlan,
        [node.id]: { kind: "install", plan },
      };
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 5000);
    }
  }

  async function requestVpnPlan(
    node: ClusterNodeView,
    enable: boolean,
  ): Promise<void> {
    error = null;
    try {
      const plan = enable
        ? (node.vpn_up_plan ?? (await clusterApi.plan(node.id, "vpn_enable")))
        : node.vpn_down_plan;
      pendingPlan = {
        ...pendingPlan,
        [node.id]: {
          kind: enable ? "vpn_up" : "vpn_down",
          plan,
          hubEndpoint: hubEndpoints[node.id] ?? "",
        },
      };
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 5000);
    }
  }

  function requestUninstallPlan(node: ClusterNodeView): void {
    pendingPlan = {
      ...pendingPlan,
      [node.id]: { kind: "uninstall", plan: node.uninstall_plan },
    };
  }

  function cancelPendingPlan(nodeId: string): void {
    const next = { ...pendingPlan };
    delete next[nodeId];
    pendingPlan = next;
  }

  async function confirmPendingPlan(node: ClusterNodeView): Promise<void> {
    const pending = pendingPlan[node.id];
    if (!pending) return;
    error = null;
    cancelPendingPlan(node.id);

    if (pending.kind === "install") {
      setNodeBusy(node.id, "Installing agent…");
      try {
        const pass = nodePassphrase[node.id] || null;
        const view = await clusterApi.install(node.id, pass, null);
        upsertNodeView(view);
        toast(`Installed agent on ${view.name}`, "ok");
      } catch (e) {
        error = errorText(e);
        toast(error, "error", 6000);
      } finally {
        setNodeBusy(node.id, null);
      }
    } else if (pending.kind === "vpn_up" || pending.kind === "vpn_down") {
      const enable = pending.kind === "vpn_up";
      setNodeBusy(node.id, enable ? "Enabling WireGuard…" : "Disabling WireGuard…");
      try {
        const view = await clusterApi.vpnEnable(
          node.id,
          enable,
          enable ? (hubEndpoints[node.id] ?? "").trim() : null,
        );
        upsertNodeView(view);
        toast(
          enable
            ? `WireGuard VPN enabled on ${view.name} (${view.wg_ip ?? "10.77.0.x"})`
            : `WireGuard VPN disabled on ${view.name}`,
          "ok",
        );
      } catch (e) {
        error = errorText(e);
        toast(error, "error", 6000);
      } finally {
        setNodeBusy(node.id, null);
      }
    } else if (pending.kind === "uninstall") {
      setNodeBusy(node.id, "Uninstalling…");
      try {
        const view = await clusterApi.uninstall(node.id);
        upsertNodeView(view);
        await refreshStatus();
        toast(`Uninstalled agent from ${view.name}`, "info");
      } catch (e) {
        error = errorText(e);
        toast(error, "error", 6000);
      } finally {
        setNodeBusy(node.id, null);
      }
    }
  }

  async function pullOnNode(node: ClusterNodeView): Promise<void> {
    const spec = (pullSelection[node.id] ?? defaultPull(node)).trim();
    if (!spec) return;
    error = null;
    setNodeBusy(node.id, `Pulling ${spec}…`);
    try {
      const view = await clusterApi.syncModel(node.id, spec, "pull", false);
      upsertNodeView(view);
      toast(`Started pulling ${spec} on ${node.name}`, "info");
    } catch (e) {
      error = errorText(e);
      if (/unknown model spec/i.test(error)) error += `\n\n${node.name} runs an older mn-engine that does not know this model. Use "Update agent…" on its card, then try again.`;
      toast(error, "error", 6000);
    } finally {
      setNodeBusy(node.id, null);
    }
  }

  function promptCopyToNode(node: ClusterNodeView): void {
    const modelId = copySelection[node.id] || localInstalled[0]?.id || "";
    const entry = localInstalled.find((m) => m.id === modelId);
    if (!entry) return;
    pendingCopy = {
      ...pendingCopy,
      [node.id]: { modelId: entry.id, bytes: entry.bytes },
    };
  }

  function cancelPendingCopy(nodeId: string): void {
    const next = { ...pendingCopy };
    delete next[nodeId];
    pendingCopy = next;
  }

  async function confirmCopyToNode(node: ClusterNodeView): Promise<void> {
    const req = pendingCopy[node.id];
    if (!req) return;
    cancelPendingCopy(node.id);
    error = null;
    setNodeBusy(node.id, `Copying ${req.modelId}…`);
    try {
      const view = await clusterApi.syncModel(
        node.id,
        req.modelId,
        "copy",
        true,
      );
      upsertNodeView(view);
      toast(`Copied ${req.modelId} to ${node.name}`, "ok");
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
    } finally {
      setNodeBusy(node.id, null);
    }
  }

  async function startModelOnNode(
    node: ClusterNodeView,
    modelId: string,
  ): Promise<void> {
    error = null;
    setNodeBusy(node.id, `Starting ${modelId}…`);
    try {
      const view = await clusterApi.startModel(node.id, modelId);
      upsertNodeView(view);
      await refreshStatus();
      toast(`Running ${modelId} on ${view.name}`, "ok");
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
    } finally {
      setNodeBusy(node.id, null);
    }
  }

  async function stopNode(
    node: ClusterNodeView,
    stopAgent = false,
  ): Promise<void> {
    error = null;
    setNodeBusy(node.id, "Stopping…");
    try {
      const view = await clusterApi.stop(node.id, stopAgent);
      upsertNodeView(view);
      await refreshStatus();
      toast(
        stopAgent ? `Stopped agent on ${view.name}` : `Stopped model on ${view.name}`,
        "info",
      );
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
    } finally {
      setNodeBusy(node.id, null);
    }
  }

  async function useNodeModelInChat(
    nodeId: string,
    modelId: string,
  ): Promise<void> {
    const ref = nodeChatModelRef(nodeId, modelId);
    ai.modelRef = ref;
    openSingleton("chat");
    await refreshStatus();
    ai.modelRef = ref;
  }

  async function changeLease(
    node: ClusterNodeView,
    value: string,
  ): Promise<void> {
    error = null;
    try {
      const hours = value === "exit" ? null : Number(value);
      const view = await clusterApi.leaseSet(node.id, hours, true);
      upsertNodeView(view);
      toast(`Updated lease on ${view.name}`, "info", 1800);
    } catch (e) {
      error = errorText(e);
      toast(error, "error");
    }
  }

  async function toggleRpc(
    node: ClusterNodeView,
    enabled: boolean,
  ): Promise<void> {
    error = null;
    setNodeBusy(node.id, enabled ? "Starting RPC…" : "Stopping RPC…");
    try {
      const view = await clusterApi.rpcSet(node.id, enabled, true);
      upsertNodeView(view);
      toast(
        enabled
          ? `Pooled VRAM RPC active on ${view.name}`
          : `Pooled VRAM RPC stopped on ${view.name}`,
        "info",
      );
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
    } finally {
      setNodeBusy(node.id, null);
    }
  }

  async function removeNode(node: ClusterNodeView): Promise<void> {
    error = null;
    try {
      await clusterApi.remove(node.id);
      nodes = nodes.filter((n) => n.id !== node.id);
      await refreshStatus();
      toast(`Removed ${node.name}`, "info", 2000);
    } catch (e) {
      error = errorText(e);
      toast(error, "error");
    }
  }
</script>

<section class="card" aria-label="Cluster">
  <div class="sec-head">
    <h4>7. Cluster</h4>
    <span class="faint small">Borrow GPUs over SSH or WireGuard</span>
    <span class="spacer"></span>
    <button class="ghost small" onclick={loadCluster} title="Refresh cluster nodes">Refresh</button>
    <button
      class="primary"
      onclick={() => (showAddForm = !showAddForm)}
      aria-expanded={showAddForm}
    >
      {showAddForm ? "Cancel" : "+ Add node"}
    </button>
  </div>

  {#if error && !(/key vault is locked/i.test(error) && nodes.some((n) => reconnectNeed(n, vaultUnlocked) === "vault"))}
    <div class="notice err small pre-err">{error}</div>
  {/if}

  {#if showAddForm}
    <form
      class="subcard"
      onsubmit={(e) => {
        e.preventDefault();
        void submitAddNode();
      }}
    >
      <div class="sec-head">
        <h5>Add cluster node</h5>
        <span class="spacer"></span>
        {#if hosts.length > 0}
          <label class="row small">
            <input
              type="radio"
              name="host-mode"
              value="existing"
              checked={hostMode === "existing"}
              onchange={() => (hostMode = "existing")}
            />
            <span>Existing Remote Lab host</span>
          </label>
          <label class="row small">
            <input
              type="radio"
              name="host-mode"
              value="new"
              checked={hostMode === "new"}
              onchange={() => (hostMode = "new")}
            />
            <span>Enter host / port / user</span>
          </label>
        {/if}
      </div>

      {#if hostMode === "existing" && hosts.length > 0}
        <div class="grid2">
          <label>
            <span>Host profile</span>
            <select bind:value={selectedHostId}>
              {#each hosts as h (h.id)}
                <option value={h.id}>{h.name} ({h.user}@{h.host}:{h.port})</option>
              {/each}
            </select>
          </label>
          <label>
            <span>Node label (optional)</span>
            <input type="text" placeholder="e.g. rocky-rx580" bind:value={nodeName} />
          </label>
        </div>
      {:else}
        <div class="grid2">
          <label>
            <span>Host or IP (or ~/.ssh/config alias)</span>
            <input
              type="text"
              class="mono"
              placeholder="192.168.1.50 or gpu-box"
              bind:value={hostAddr}
              required
            />
          </label>
          <label>
            <span>User</span>
            <input
              type="text"
              class="mono"
              placeholder="ubuntu (or from ~/.ssh/config)"
              bind:value={hostUser}
            />
          </label>
          <label>
            <span>SSH port</span>
            <input type="number" min="1" max="65535" bind:value={hostPort} />
          </label>
          <label>
            <span>Node label (optional)</span>
            <input type="text" placeholder="e.g. rocky-rx580" bind:value={nodeName} />
          </label>
        </div>
      {/if}

      <div class="auth-box">
        <div class="row small wrap">
          <span class="dim">SSH credentials:</span>
          <label class="row">
            <input
              type="radio"
              name="auth-mode"
              value="key_file"
              checked={authMode === "key_file"}
              onchange={() => (authMode = "key_file")}
            />
            <span>Use my SSH key file</span>
          </label>
          <label class="row">
            <input
              type="radio"
              name="auth-mode"
              value="vault_key"
              checked={authMode === "vault_key"}
              onchange={() => (authMode = "vault_key")}
            />
            <span>Key from vault</span>
          </label>
          <label class="row">
            <input
              type="radio"
              name="auth-mode"
              value="password"
              checked={authMode === "password"}
              onchange={() => (authMode = "password")}
            />
            <span>One-time password (copy_id only)</span>
          </label>
        </div>

        {#if authMode === "key_file"}
          <div class="grid2">
            <label>
              <span>Private key path</span>
              <input
                type="text"
                class="mono"
                placeholder={DEFAULT_SSH_KEY_PATH}
                bind:value={keyFilePath}
              />
            </label>
            <label>
              <span>Key passphrase (if encrypted; never stored)</span>
              <input
                type="password"
                placeholder="optional passphrase"
                bind:value={keyPassphrase}
                autocomplete="off"
              />
            </label>
          </div>
          <label class="stack-f small">
            <span>One-time SSH password to install this key via copy_id (optional; never stored)</span>
            <input
              type="password"
              placeholder="leave blank if key is already in authorized_keys"
              bind:value={oneTimePassword}
              autocomplete="off"
            />
          </label>
        {:else if authMode === "vault_key"}
          {#if !vaultUnlocked}
            <p class="amber small">
              The Remote Lab key vault is currently locked. Unlock it in Remote Lab, or pick "Use my SSH key file".
            </p>
          {:else if vaultKeys.length === 0}
            <p class="faint small">
              No keys in the vault yet. Use a one-time password below to generate &amp; install one automatically.
            </p>
          {:else}
            <label class="stack-f">
              <span>Vault SSH key</span>
              <select bind:value={selectedKeyId}>
                {#each vaultKeys as k (k.id)}
                  <option value={k.id}>{k.name} · {k.algorithm} ({k.fingerprint})</option>
                {/each}
              </select>
            </label>
          {/if}
          <label class="stack-f small">
            <span>One-time SSH password for copy_id (optional; never stored)</span>
            <input
              type="password"
              placeholder="leave blank if key is already installed on the host"
              bind:value={oneTimePassword}
              autocomplete="off"
            />
          </label>
        {:else}
          <label class="stack-f">
            <span>One-time SSH password (used once to install a key via copy_id; never stored)</span>
            <input
              type="password"
              placeholder="SSH password"
              bind:value={oneTimePassword}
              autocomplete="off"
              required
            />
          </label>
        {/if}
      </div>

      <div class="row end">
        <button type="button" class="ghost" onclick={() => (showAddForm = false)}>
          Cancel
        </button>
        <button type="submit" class="primary" disabled={addingNode}>
          {addingNode ? "Connecting & Probing…" : "Add & Probe node"}
        </button>
      </div>
    </form>
  {/if}

  {#if nodes.length === 0}
    <p class="faint small">
      No cluster nodes configured. Point Maker's Notebook at a desktop, laptop or server with SSH to borrow its GPU.
    </p>
  {:else}
    <ul class="list">
      {#each nodes as node (node.id)}
        {@const busy = busyNode[node.id]}
        {@const probe = node.probe}
        {@const runningModel =
          node.info?.server.state === "running" ? node.info.server.model : null}
        {@const nodeModels = node.info?.models ?? []}
        {@const planConfirm = pendingPlan[node.id]}
        {@const copyConfirm = pendingCopy[node.id]}
        {@const pullProg = node.pull_progress}
        {@const copyProg = node.copy_progress}
        {@const leaseVal = leaseSelectorValue(node.lease, nowMs)}
        <li class="node-card">
          <!-- Header: node name, online status, latency, transport, lease countdown -->
          <div class="node-head">
            <span class="bold">{node.name}</span>
            {#if node.host}
              <span class="mono faint small">
                {node.host.user}@{node.host.host}:{node.host.port}
              </span>
            {/if}
            {#if node.installed}
              <span
                class="badge"
                class:ok={node.online}
                class:bad={!node.online}
              >
                {node.online ? "online" : "offline"}
              </span>
            {:else}
              <span class="badge dim">not installed</span>
            {/if}
            {#if node.latency_ms !== null}
              <span class="chip mono">{node.latency_ms} ms</span>
            {/if}
            <span class="chip mono" title="Encrypted transport">
              {node.transport === "wireguard"
                ? `wg ${node.wg_ip ?? "10.77.0.x"}:${node.agent_port}`
                : node.local_port
                  ? `ssh 127.0.0.1:${node.local_port}`
                  : "ssh tunnel"}
            </span>
            <span class="chip mono" title="Node lease countdown">
              lease: {formatLeaseCountdown(node.lease, nowMs)}
            </span>
            <span class="spacer"></span>
            <label class="row small">
              <span class="faint">Lease</span>
              <select
                value={leaseVal}
                onchange={(e) => void changeLease(node, e.currentTarget.value)}
                aria-label="Lease duration for {node.name}"
              >
                <option value="exit">Until app exit</option>
                <option value="1">1 hour</option>
                <option value="4">4 hours</option>
                <option value="12">12 hours</option>
              </select>
            </label>
            {#if reconnectNeed(node, vaultUnlocked) === "reconnect"}
              <button
                class="primary small"
                onclick={() => void reconnect(node)}
                disabled={!!busy}
                title="Reconnect over SSH now and restart the node agent if it is not running"
              >
                Reconnect
              </button>
            {/if}
            <button
              class="ghost small"
              onclick={() => void probeNode(node)}
              disabled={!!busy}
            >
              {probe ? "Re-probe" : "Probe"}
            </button>
            {#if node.installed}
              <button
                class="ghost small"
                onclick={() => requestUninstallPlan(node)}
                disabled={!!busy}
              >
                Uninstall
              </button>
            {:else}
              <button
                class="ghost small"
                onclick={() => void removeNode(node)}
                disabled={!!busy}
                title="Remove node record"
              >
                Remove
              </button>
            {/if}
          </div>

          {#if busy}
            <div class="amber small mono">{busy}</div>
          {/if}

          {#if reconnectNeed(node, vaultUnlocked) === "vault"}
            <form
              class="notice err small row wrap"
              onsubmit={(e) => {
                e.preventDefault();
                void unlockVaultAndReconnect();
              }}
            >
              <span>This node's SSH key is in the key vault, which is locked.</span>
              <input
                type="password"
                placeholder="Key vault passphrase"
                aria-label="Key vault passphrase"
                bind:value={vaultPass}
              />
              <button type="submit" class="primary small" disabled={!vaultPass || !!busy}>
                Unlock &amp; reconnect
              </button>
            </form>
          {:else if node.last_error}
            <div class="notice err small mono pre-err">{node.last_error}</div>
          {/if}

          <!-- First-connection host key verification -->
          {#if node.unknown_host_fingerprint}
            <div class="subcard warn-box">
              <div class="small">
                <b>Verify SSH host key fingerprint:</b>
                <code class="mono">{node.unknown_host_fingerprint}</code>
              </div>
              <div class="row end">
                <button
                  class="primary"
                  onclick={() =>
                    void probeNode(node, node.unknown_host_fingerprint)}
                  disabled={!!busy}
                >
                  Trust host key &amp; Probe
                </button>
              </div>
            </div>
          {/if}

          <!-- Passphrase prompt for encrypted SSH key file (never stored) -->
          {#if node.needs_key_passphrase || (node.key_path && !probe)}
            <div class="row small">
              <span class="faint mono">{node.key_path}</span>
              <input
                type="password"
                placeholder="Key passphrase (memory only, never stored)"
                value={nodePassphrase[node.id] ?? ""}
                oninput={(e) =>
                  (nodePassphrase = {
                    ...nodePassphrase,
                    [node.id]: e.currentTarget.value,
                  })}
              />
              {#if node.installed}
                <button
                  class="primary"
                  onclick={() => void reconnect(node)}
                  disabled={!!busy}
                >
                  Unlock &amp; reconnect
                </button>
              {:else}
                <button
                  onclick={() => void probeNode(node)}
                  disabled={!!busy}
                >
                  Unlock &amp; Probe
                </button>
              {/if}
            </div>
          {/if}

          <!-- Probe card -->
          {#if probe}
            <div class="subcard probe-card">
              <div class="row wrap small">
                <span class="bold">Probe:</span>
                <span
                  class="badge"
                  class:ok={probe.supported}
                  class:bad={!probe.supported}
                >
                  {probe.supported ? "supported" : "unsupported"}
                </span>
                <span class="mono">{formatProbeSummary(probe)}</span>
              </div>
              <div class="meta-line small">
                <span>CPU: <b class="mono">{probe.cpu_cores} threads</b></span>
                <span>
                  Vulkan:
                  <b class="mono">
                    {probe.vulkan_loader
                      ? "present"
                      : probe.gpus.some((g) => g.vendor === "amd" || g.vendor === "intel") &&
                          !probe.passwordless_sudo
                        ? "user-space (<install_dir>/vk)"
                        : "not found"}
                  </b>
                </span>
                <span>
                  OpenMP (libgomp):
                  <b class="mono">{probe.libgomp ? "present" : "fetch user-space"}</b>
                </span>
                <span>
                  Service:
                  <b class="mono">
                    {probe.systemd_user ? "systemd-run --user" : "setsid nohup"}
                  </b>
                </span>
                <span>
                  Package mgr: <b class="mono">{probe.pkg_manager}</b>
                </span>
              </div>

              {#if !probe.supported && probe.unsupported_reasons.length > 0}
                <div class="notice err small">
                  {probe.unsupported_reasons.join(" · ")}
                </div>
              {/if}

              {#if probe.supported && !planConfirm}
                <div class="row end">
                  {#if node.installed}
                    <span class="small faint">Sends this machine's mn-engine and its llama.cpp build to the node (newer models need it).</span>
                  {/if}
                  <button
                    class={node.installed ? "ghost" : "primary"}
                    onclick={() => void requestInstallPlan(node)}
                    disabled={!!busy}
                  >
                    {node.installed ? "Update agent…" : "Install agent…"}
                  </button>
                </div>
              {/if}
            </div>
          {/if}

          <!-- Plan confirmation box: shows exact uploads and remote shell commands before execution -->
          {#if planConfirm}
            {@const lines = formatPlanLines(planConfirm.plan)}
            <div class="subcard plan-box" role="region" aria-label="Remote execution plan">
              <div class="sec-head">
                <h5>
                  {#if planConfirm.kind === "install"}
                    Confirm agent installation plan on {node.name}
                  {:else if planConfirm.kind === "vpn_up"}
                    Confirm privileged WireGuard VPN setup on {node.name}
                  {:else if planConfirm.kind === "vpn_down"}
                    Confirm WireGuard VPN teardown on {node.name}
                  {:else}
                    Confirm agent uninstall on {node.name}
                  {/if}
                </h5>
                <span class="faint small">
                  Nothing runs until you confirm below
                </span>
              </div>
              {#if planConfirm.kind === "vpn_up"}
                <label class="stack-f small">
                  <span>Reachable hub endpoint on this machine (IP:51877)</span>
                  <input
                    type="text"
                    class="mono"
                    placeholder="e.g. 192.168.1.10:51877"
                    value={hubEndpoints[node.id] ?? ""}
                    oninput={(e) =>
                      (hubEndpoints = {
                        ...hubEndpoints,
                        [node.id]: e.currentTarget.value,
                      })}
                  />
                </label>
                <div class="small faint mono">
                  # local hub command: pkexec wg-quick up &lt;app data&gt;/cluster/wg/mnwg0.conf
                </div>
              {/if}
              <pre class="log mono">{lines.join("\n")}</pre>
              <div class="row end">
                <button
                  class="ghost"
                  onclick={() => cancelPendingPlan(node.id)}
                >
                  Cancel
                </button>
                <button
                  class="primary"
                  onclick={() => void confirmPendingPlan(node)}
                  disabled={!!busy ||
                    (planConfirm.kind === "vpn_up" &&
                      !(hubEndpoints[node.id] ?? "").trim())}
                >
                  Confirm &amp; Execute
                </button>
              </div>
            </div>
          {/if}

          <!-- Running model & models on the node -->
          {#if node.installed}
            <div class="subcard">
              <div class="sec-head">
                <h5>Models on {node.name}</h5>
                {#if runningModel}
                  <span class="badge ok mono">Running {runningModel}</span>
                  <span class="spacer"></span>
                  <button
                    class="primary"
                    onclick={() => void useNodeModelInChat(node.id, runningModel)}
                  >
                    Use in AI chat
                  </button>
                  <button
                    onclick={() => void stopNode(node, false)}
                    disabled={!!busy}
                  >
                    Stop model
                  </button>
                {:else}
                  <span class="faint small">{nodeModels.length} installed</span>
                  <span class="spacer"></span>
                {/if}
                <button
                  class="ghost small"
                  onclick={() => void stopNode(node, true)}
                  disabled={!!busy}
                  title="Stop the remote mn-engine agent process"
                >
                  Stop agent
                </button>
              </div>

              {#if nodeModels.length > 0}
                <ul class="list">
                  {#each nodeModels as m (m.id)}
                    {@const isRunning = runningModel === m.id}
                    <li class="item">
                      <div class="item-main">
                        <div class="item-title">
                          <span class="mono bold">{m.id}</span>
                          <span class="chip mono">{formatBytes(m.bytes)}</span>
                          {#if m.mmproj}<span class="chip">vision</span>{/if}
                        </div>
                        <div class="item-sub faint small mono">
                          {nodeChatModelRef(node.id, m.id)}
                        </div>
                      </div>
                      <div class="item-actions">
                        {#if isRunning}
                          <button
                            class="primary"
                            onclick={() => void useNodeModelInChat(node.id, m.id)}
                          >
                            Use in AI chat
                          </button>
                          <button
                            onclick={() => void stopNode(node, false)}
                            disabled={!!busy}
                          >
                            Stop
                          </button>
                        {:else}
                          <button
                            class="primary"
                            onclick={() => void startModelOnNode(node, m.id)}
                            disabled={!!busy}
                          >
                            Start
                          </button>
                        {/if}
                      </div>
                    </li>
                  {/each}
                </ul>
              {:else}
                <p class="faint small">
                  No models on this node yet. Pull directly on the node or copy an installed model from this machine.
                </p>
              {/if}

              <!-- Pull on node & Copy from this machine controls -->
              <div class="sync-grid">
                <div class="small bold">Put a model on {node.name}</div>
                <div class="small faint">Download on the node (fastest: it fetches straight from Hugging Face)</div>
                <div class="row">
                  <select
                    class="grow"
                    value={pullSelection[node.id] ?? defaultPull(node)}
                    onchange={(e) =>
                      (pullSelection = {
                        ...pullSelection,
                        [node.id]: e.currentTarget.value,
                      })}
                    aria-label="Model to pull on {node.name}"
                  >
                    {#if catalog.length === 0}
                      <option value="">(model catalog not loaded)</option>
                    {/if}
                    {#each catalog as c (c.id)}
                      {@const fit = nodeFit(c.bytes, node.probe)}
                      <option value={c.id} disabled={fit === "too_big"}>
                        {c.name} · {formatBytes(c.bytes)}{fit !== "unknown" ? ` · ${nodeFitLabel(fit)}` : ""}
                      </option>
                    {/each}
                  </select>
                  <button
                    onclick={() => void pullOnNode(node)}
                    disabled={!!busy || catalog.length === 0}
                    title="Node downloads directly from Hugging Face and verifies SHA-256"
                  >
                    Download on {node.name}
                  </button>
                </div>

                <div class="small faint">Or send a model already on this machine (over SSH; slower)</div>
                <div class="row">
                  <select
                    class="grow"
                    value={copySelection[node.id] ?? localInstalled[0]?.id ?? ""}
                    onchange={(e) =>
                      (copySelection = {
                        ...copySelection,
                        [node.id]: e.currentTarget.value,
                      })}
                    aria-label="Local model to copy to {node.name}"
                  >
                    {#if localInstalled.length === 0}
                      <option value="">(no local models installed)</option>
                    {:else}
                      {#each localInstalled as lm (lm.id)}
                        {@const fit = nodeFit(lm.bytes, node.probe)}
                        <option value={lm.id} disabled={fit === "too_big"}>
                          {lm.id} · {formatBytes(lm.bytes)}{fit !== "unknown" ? ` · ${nodeFitLabel(fit)}` : ""}
                        </option>
                      {/each}
                    {/if}
                  </select>
                  <button
                    onclick={() => promptCopyToNode(node)}
                    disabled={!!busy || localInstalled.length === 0}
                    title="Upload local GGUF over SFTP (.part resume) and register on node"
                  >
                    Send to {node.name}…
                  </button>
                </div>
              </div>

              {#if copyConfirm}
                <div class="subcard warn-box">
                  <div class="small">
                    {formatCopySizeWarning(copyConfirm.modelId, copyConfirm.bytes)}
                  </div>
                  <div class="row end">
                    <button
                      class="ghost"
                      onclick={() => cancelPendingCopy(node.id)}
                    >
                      Cancel
                    </button>
                    <button
                      class="primary"
                      onclick={() => void confirmCopyToNode(node)}
                      disabled={!!busy}
                    >
                      Confirm Copy ({formatBytes(copyConfirm.bytes)})
                    </button>
                  </div>
                </div>
              {/if}

              {#if pullProg && pullProg.state === "running"}
                {@const pct = progressPercent(pullProg.done, pullProg.total)}
                <div class="progress-wrap">
                  <div class="progress-bar">
                    <div class="progress-fill" style="width: {pct}%"></div>
                  </div>
                  <div class="small mono faint">
                    Pulling {pullProg.model_id ?? pullProg.spec ?? "model"}:
                    {formatBytes(pullProg.done)} / {formatBytes(pullProg.total)} ({pct}%)
                  </div>
                </div>
              {/if}

              {#if copyProg}
                {@const pct = progressPercent(
                  copyProg.done_bytes,
                  copyProg.total_bytes,
                )}
                <div class="progress-wrap">
                  <div class="progress-bar">
                    <div class="progress-fill" style="width: {pct}%"></div>
                  </div>
                  <div class="small mono faint">
                    Uploading {copyProg.model}.part:
                    {formatBytes(copyProg.done_bytes)} / {formatBytes(copyProg.total_bytes)} ({pct}%)
                  </div>
                </div>
              {/if}
            </div>

            <!-- Transport (WireGuard toggle) & Pooled VRAM (RPC) -->
            <div class="subcard row wrap small">
              <div class="row">
                <span class="bold">WireGuard VPN:</span>
                {#if node.transport === "wireguard"}
                  <span class="badge ok mono">{node.wg_ip ?? "10.77.0.x"}</span>
                  <button
                    class="ghost small"
                    onclick={() => void requestVpnPlan(node, false)}
                    disabled={!!busy}
                  >
                    Disable VPN…
                  </button>
                {:else}
                  <span class="faint">off (using SSH tunnel)</span>
                  <button
                    class="ghost small"
                    onclick={() => void requestVpnPlan(node, true)}
                    disabled={!!busy || !probe?.passwordless_sudo}
                    title={probe?.passwordless_sudo
                      ? "Review privileged WireGuard commands"
                      : "WireGuard requires passwordless sudo on the node"}
                  >
                    Enable WireGuard…
                  </button>
                {/if}
              </div>

              <span class="spacer"></span>

              <div class="row">
                <label
                  class="row"
                  title="Experimental: run ggml-rpc-server bound only to loopback or WireGuard so the local engine can split layers across machines (--rpc)"
                >
                  <input
                    type="checkbox"
                    checked={node.rpc}
                    onchange={(e) =>
                      void toggleRpc(node, e.currentTarget.checked)}
                    disabled={!!busy}
                  />
                  <span>Pooled VRAM (ggml-rpc-server)</span>
                </label>
                {#if node.rpc}
                  <span class="chip mono">
                    {node.transport === "wireguard"
                      ? `${node.wg_ip ?? "10.77.0.x"}:50052`
                      : node.rpc_local_port
                        ? `127.0.0.1:${node.rpc_local_port}`
                        : "loopback only"}
                  </span>
                {/if}
              </div>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  <FleetPanel {nodes} />
</section>

<style>
  .small {
    font-size: 12px;
  }
  .bold {
    font-weight: 600;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel);
    padding: 10px 12px;
    margin-bottom: 10px;
  }
  .subcard {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg);
    padding: 8px 10px;
    margin-top: 8px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .warn-box {
    border-color: var(--amber);
    background: var(--amber-dim);
  }
  .plan-box {
    border-color: var(--cyan);
  }
  .sec-head {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .sec-head h4,
  .sec-head h5 {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
  }
  .node-card {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel-2);
    padding: 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .node-head {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .auth-box {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 8px;
    background: var(--panel);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .grid2 {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  .grid2 label,
  .stack-f {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .sync-grid {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-top: 4px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .row.wrap {
    flex-wrap: wrap;
  }
  .row.end {
    justify-content: flex-end;
  }
  .grow {
    flex: 1;
    min-width: 140px;
  }
  .meta-line {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    color: var(--fg-dim);
  }
  .badge {
    display: inline-flex;
    align-items: center;
    padding: 1px 6px;
    border-radius: var(--radius);
    border: 1px solid var(--border-strong);
    font-family: var(--mono);
    font-size: 11px;
    color: var(--fg-dim);
    background: var(--panel-2);
  }
  .badge.ok {
    color: var(--green);
    border-color: var(--green);
  }
  .badge.bad {
    color: var(--red);
    border-color: var(--red);
  }
  .badge.dim {
    color: var(--fg-dim);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    padding: 0 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    font-size: 11px;
    color: var(--fg-dim);
    background: var(--bg);
  }
  .list {
    list-style: none;
    padding: 0;
    margin: 6px 0 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 6px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel);
  }
  .item-main {
    flex: 1;
    min-width: 0;
  }
  .item-title {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .item-sub {
    margin-top: 2px;
  }
  .item-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .log {
    max-height: 200px;
    overflow: auto;
    margin: 4px 0;
    padding: 6px 8px;
    font-size: 11px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--fg);
    background: var(--panel-2);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .pre-err {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .progress-wrap {
    margin-top: 4px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .progress-bar {
    width: 100%;
    height: 6px;
    background: var(--panel-2);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .progress-fill {
    height: 100%;
    background: var(--cyan);
  }
</style>
