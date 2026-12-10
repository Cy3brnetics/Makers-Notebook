<script lang="ts">
  import { onMount } from "svelte";
  import { aiApi, type AiStatus, type BudgetLimits, type FallbackStep, type Preset } from "../aiapi";
  import { refreshStatus } from "../ai.svelte";
  import { assist, AUTOCOMPLETE_ROLE, autocompleteChoices, QUICK_ROLE, setAssist, setCocreation } from "../assist.svelte";
  import { promptSecure, refreshSecure } from "../secure.svelte";
  import { app, errorText, toast } from "../state.svelte";

  let { onconfig }: { onconfig?: () => void } = $props();
  // Providers, credentials, fallback order, budget caps and privacy options.
  // API keys go to the encrypted Response Vault; .maker/ai/pool.json holds only references.
  let st = $state<AiStatus | null>(null);
  let presets = $state<Preset[]>([]);
  let problem = $state<string | null>(null);

  let preset = $state("ollama");
  let newProviderId = $state("");
  let newUrl = $state("");
  let credProvider = $state("");
  let credId = $state("");
  let credKey = $state("");
  let keyEdit = $state<Record<string, string>>({});
  let testResult = $state<Record<string, string>>({});
  let fbCred = $state("");
  let fbModel = $state("");
  let budget = $state<BudgetLimits>({});
  let priv = $state({ cloud_allowed: true, local_only: "", whitelist: "", blacklist: "", context_radius: "file", default_model: "", ai_metadata: true });

  async function load(): Promise<void> {
    try {
      st = await aiApi.status();
      budget = { ...st.limits };
      priv = {
        cloud_allowed: st.privacy.cloud_allowed,
        local_only: st.privacy.local_only.join("\n"),
        whitelist: st.privacy.whitelist.join("\n"),
        blacklist: st.privacy.blacklist.join("\n"),
        context_radius: st.privacy.context_radius,
        default_model: st.privacy.default_model ?? "",
        ai_metadata: st.privacy.ai_metadata,
      };
      credProvider ||= st.providers[0]?.id ?? "";
      fbCred ||= st.credentials[0]?.id ?? "";
      await refreshStatus();
    } catch (e) {
      problem = errorText(e);
    }
  }

  onMount(() => {
    void aiApi.presets().then((p) => (presets = p));
    void load();
  });

  async function act(fn: () => Promise<unknown>, ok?: string): Promise<void> {
    problem = null;
    try {
      await fn();
      if (ok) toast(ok, "ok", 1500);
      await load();
    } catch (e) {
      problem = errorText(e);
    }
  }

  const lines = (s: string): string[] => s.split("\n").map((x) => x.trim()).filter(Boolean);
  const num = (v: unknown): number | null => (v === "" || v == null || Number.isNaN(+v) ? null : +v);
  const cur = $derived(presets.find((p) => p.id === preset));

  async function unlock(): Promise<void> {
    if (await promptSecure("vault")) {
      await refreshSecure();
      await load();
    }
  }

  function moveStep(i: number, d: number): void {
    if (!st) return;
    const f: FallbackStep[] = [...st.fallback];
    const j = i + d;
    if (j < 0 || j >= f.length) return;
    [f[i], f[j]] = [f[j], f[i]];
    void act(() => aiApi.fallbackSet(f));
  }
</script>

<h4>AI <span class="faint small">(optional: nothing else in the app depends on it)</span></h4>
{#if problem}<div class="notice err">{problem}</div>{/if}
{#if st}
  {#if !st.configured}<p class="hint">No provider configured. Add a local server (no key) or an API key. Consumer subscriptions (Pro/Max/Plus) are not supported.</p>{/if}
  <p class="hint">
    API keys are stored encrypted in the Response Vault, never in the project. Cloud providers need the vault unlocked.
    Vault: {st.vault.configured ? (st.vault.unlocked ? "unlocked" : "locked") : "not set up"}.
    {#if !st.vault.unlocked}<button class="ghost" onclick={unlock}>{st.vault.configured ? "Unlock" : "Set up"}</button>{/if}
  </p>

  <h5>Providers</h5>
  {#each st.providers as p (p.id)}
    <div class="field"><span><b>{p.id}</b> <span class="faint">{p.class}</span></span><span class="mono small">{p.base_url}</span><button class="ghost" onclick={() => act(() => aiApi.providerRemove(p.id))}>Remove</button></div>
  {/each}
  <div class="field">
    <select bind:value={preset} aria-label="Provider preset">{#each presets as p (p.id)}<option value={p.id}>{p.label}</option>{/each}</select>
    <input type="text" placeholder="id (optional)" bind:value={newProviderId} />
    {#if cur?.custom_url}<input type="text" class="mono" placeholder="https://host/v1" bind:value={newUrl} />{/if}
    <button onclick={() => act(() => aiApi.providerAdd(preset, newProviderId || null, newUrl || null), "Provider added")}>Add</button>
  </div>

  <h5>Credentials</h5>
  {#each st.credentials as c (c.id)}
    <div class="cred">
      <div class="field">
        <span><b>{c.id}</b> on {c.provider} <span class="faint">{c.secret ? `key in ${c.secret}` : "no key"}</span></span>
        <label class="small">priority <input type="number" style="width:60px" value={c.priority} onchange={(e) => act(() => aiApi.credentialUpdate(c.id, +e.currentTarget.value, null))} /></label>
        <button class="ghost" onclick={() => act(async () => { const m = await aiApi.credentialTest(c.id); testResult[c.id] = `OK: ${m.length} models`; })}>Test</button>
        <button class="ghost" onclick={() => act(async () => { const had = await aiApi.credentialRemove(c.id); if (!had && c.secret === "vault") toast("Removed. The stored key stays encrypted in the vault (it was locked).", "info"); })}>Remove</button>
      </div>
      {#if testResult[c.id]}<div class="small ok">{testResult[c.id]}</div>{/if}
      {#if c.cooling_down_until_ms}<div class="small warn">cooling down: {c.last_failure}</div>{/if}
      {#if c.secret !== "env"}
        <div class="field">
          <input type="password" autocomplete="off" placeholder="replace API key" bind:value={keyEdit[c.id]} />
          <button class="ghost" disabled={!keyEdit[c.id]} onclick={() => act(async () => { await aiApi.credentialSetKey(c.id, keyEdit[c.id]); keyEdit[c.id] = ""; }, "Key stored")}>Save key</button>
        </div>
      {/if}
    </div>
  {/each}
  <div class="field">
    <select bind:value={credProvider} aria-label="Provider">{#each st.providers as p (p.id)}<option value={p.id}>{p.id}</option>{/each}</select>
    <input type="text" placeholder="credential id" bind:value={credId} />
    <input type="password" autocomplete="off" placeholder="API key (blank for local)" bind:value={credKey} />
    <button onclick={() => act(async () => { await aiApi.credentialAdd(credProvider, credId, credKey || null); credKey = ""; credId = ""; }, "Credential added")}>Add</button>
  </div>

  <h5>Fallback order</h5>
  <p class="hint">Tried after the chosen model's own credentials fail (rate limit, quota). It never sends a request that must stay local to a cloud provider.</p>
  {#each st.fallback as f, i (i)}
    <div class="field"><span class="mono">{i + 1}. {f.credential}: {f.model}</span>
      <button class="ghost" onclick={() => moveStep(i, -1)} aria-label="Up">↑</button>
      <button class="ghost" onclick={() => moveStep(i, 1)} aria-label="Down">↓</button>
      <button class="ghost" onclick={() => act(() => aiApi.fallbackSet(st!.fallback.filter((_, j) => j !== i)))}>Remove</button>
    </div>
  {/each}
  <div class="field">
    <select bind:value={fbCred} aria-label="Credential">{#each st.credentials as c (c.id)}<option value={c.id}>{c.id}</option>{/each}</select>
    <input type="text" class="mono" list="mn-fb-models" placeholder="model, e.g. ollama/llama3 or registry:fast" bind:value={fbModel} />
    <datalist id="mn-fb-models">{#each [...st.aliases, ...st.models.map((m) => m.id)] as m (m)}<option value={m}></option>{/each}</datalist>
    <button disabled={!fbCred || !fbModel} onclick={() => act(async () => { await aiApi.fallbackSet([...st!.fallback, { credential: fbCred, model: fbModel }]); fbModel = ""; })}>Add step</button>
  </div>

  <h5>Budget caps <span class="faint small">(blank = no cap)</span></h5>
  {#if st.budget}<p class="hint">Used: today {st.budget.day.tokens.toLocaleString()} tok / ${st.budget.day.usd.toFixed(4)}; month {st.budget.month.tokens.toLocaleString()} tok / ${st.budget.month.usd.toFixed(4)}</p>{/if}
  <div class="field"><span>Daily tokens</span><input type="number" min="0" value={budget.daily_tokens ?? ""} oninput={(e) => (budget.daily_tokens = num(e.currentTarget.value))} /></div>
  <div class="field"><span>Monthly tokens</span><input type="number" min="0" value={budget.monthly_tokens ?? ""} oninput={(e) => (budget.monthly_tokens = num(e.currentTarget.value))} /></div>
  <div class="field"><span>Daily USD</span><input type="number" min="0" step="0.01" value={budget.daily_usd ?? ""} oninput={(e) => (budget.daily_usd = num(e.currentTarget.value))} /></div>
  <div class="field"><span>Monthly USD</span><input type="number" min="0" step="0.01" value={budget.monthly_usd ?? ""} oninput={(e) => (budget.monthly_usd = num(e.currentTarget.value))} /></div>
  <button onclick={() => act(() => aiApi.budgetSet({ ...budget }), "Budget saved")}>Save budget</button>

  <h5>Co-creation <span class="faint small">(per user, this machine)</span></h5>
  <label class="field" title="Off = standby: no ghost-text timers, requests or tokens. Chat, Suggest message and Summary still work when you press their buttons."><span>Background AI (ghost text)</span><input type="checkbox" checked={assist.cocreation} onchange={(e) => setCocreation(e.currentTarget.checked)} /></label>
  <label class="field"><span>Ghost text model</span>
    <select value={assist.autocompleteModel} onchange={(e) => setAssist({ autocompleteModel: e.currentTarget.value })} aria-label="Ghost text model">
      <option value="">off</option>
      <option value={AUTOCOMPLETE_ROLE}>Autocomplete role (Settings › Agents)</option>
      {#each autocompleteChoices() as m (m)}<option value={m}>{m}</option>{/each}
    </select>
  </label>
  <label class="field" title="Optional second model asked after a longer pause (750 ms) for a few lines instead of one."><span>Multi-line model</span>
    <select value={assist.deepModel} onchange={(e) => setAssist({ deepModel: e.currentTarget.value })} aria-label="Multi-line ghost text model">
      <option value="">none</option>
      {#each autocompleteChoices() as m (m)}<option value={m}>{m}</option>{/each}
    </select>
  </label>
  <label class="field" title="Used by Suggest message in version control. Empty = the default model."><span>Commit message model</span>
    <select value={assist.commitModel} onchange={(e) => setAssist({ commitModel: e.currentTarget.value })} aria-label="Commit message model">
      <option value="">default model</option>
      <option value={QUICK_ROLE}>Quick role (Settings › Agents)</option>
      {#each autocompleteChoices() as m (m)}<option value={m}>{m}</option>{/each}
    </select>
  </label>
  <p class="hint">Ghost text sends the text around the cursor through the same privacy firewall as chat. Encrypted notes and blocked files never get suggestions. Tab accepts, Esc dismisses, Ctrl+Right accepts one word.</p>

  <h5>Privacy <span class="faint small">(.maker/config.json, "ai")</span></h5>
  <label class="field"><span>Allow cloud providers</span><input type="checkbox" bind:checked={priv.cloud_allowed} /></label>
  <label class="field"><span>Context radius</span>
    <select bind:value={priv.context_radius}><option value="line">line</option><option value="block">block</option><option value="file">file</option><option value="open_files">open files</option></select>
  </label>
  <label class="field col-f"><span>Local-only globs (one per line)</span><textarea rows="3" class="mono" bind:value={priv.local_only}></textarea></label>
  <label class="field col-f"><span>Never send (blacklist globs)</span><textarea rows="2" class="mono" bind:value={priv.blacklist}></textarea></label>
  <label class="field col-f"><span>Only allow (whitelist globs, empty = all)</span><textarea rows="2" class="mono" bind:value={priv.whitelist}></textarea></label>
  <label class="field"><span>Default model</span><input type="text" class="mono" placeholder="registry:fast" bind:value={priv.default_model} /></label>
  <label class="field" title="Summaries and tags are stored as sidecars under .maker/ai/meta/. Off: nothing is written there and existing sidecars are not shown."><span>Keep AI summaries in .maker/ai/meta/</span><input type="checkbox" bind:checked={priv.ai_metadata} /></label>
  <p class="hint">.env files, private keys, credential files and #encrypted notes are always blocked. Detected secrets are masked before sending.</p>
  <button onclick={() => act(async () => { app.project = await aiApi.privacySet({ cloud_allowed: priv.cloud_allowed, local_only: lines(priv.local_only), whitelist: lines(priv.whitelist), blacklist: lines(priv.blacklist), context_radius: priv.context_radius, default_model: priv.default_model.trim() || null, ai_metadata: priv.ai_metadata }); onconfig?.(); }, "Privacy options saved")}>Save privacy</button>
{:else}
  <p class="hint">Open a project to configure AI.</p>
{/if}

<style>
  .small {
    font-size: 11px;
  }
  .ok {
    color: var(--green);
  }
  .warn {
    color: var(--amber, #f59e0b);
  }
  .cred {
    border-top: 1px solid var(--border);
    padding-top: 4px;
  }
  .col-f {
    flex-direction: column;
    align-items: stretch;
  }
</style>
