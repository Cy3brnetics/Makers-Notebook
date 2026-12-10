<script lang="ts">
  import { terminalHost } from "../terminalhost.svelte";
  import { app, type Column } from "../state.svelte";
  import EditorColumn from "./EditorColumn.svelte";
  import BuildColumn from "./BuildColumn.svelte";
  import ChecksColumn from "./ChecksColumn.svelte";
  import SettingsColumn from "./SettingsColumn.svelte";
  import ProjectVaultColumn from "./ProjectVaultColumn.svelte";
  import KanbanColumn from "./KanbanColumn.svelte";
  import TasksColumn from "./TasksColumn.svelte";
  import MindmapColumn from "./MindmapColumn.svelte";
  import InspectorColumn from "./InspectorColumn.svelte";
  import CalendarColumn from "./CalendarColumn.svelte";
  import WorkbenchColumn from "./WorkbenchColumn.svelte";
  import TemplatesColumn from "./TemplatesColumn.svelte";
  import VcsColumn from "./VcsColumn.svelte";
  import RemoteColumn from "./RemoteColumn.svelte";
  import CadColumn from "./CadColumn.svelte";
  import BackupsColumn from "./BackupsColumn.svelte";
  import MeshColumn from "./MeshColumn.svelte";
  import GcodeColumn from "./GcodeColumn.svelte";
  import KicadColumn from "./KicadColumn.svelte";
  import ChatColumn from "./ChatColumn.svelte";
  import EngineColumn from "./EngineColumn.svelte";
  import PluginsColumn from "./PluginsColumn.svelte";
  import WebColumn from "./WebColumn.svelte";
  import KeysColumn from "./KeysColumn.svelte";
  import LibraryColumn from "./LibraryColumn.svelte";
  import PluginColumn from "./PluginColumn.svelte";
  import ClaudeColumn from "./ClaudeColumn.svelte";
  import InventoryColumn from "./InventoryColumn.svelte";
  import TransfersColumn from "./TransfersColumn.svelte";
  import BleColumn from "./BleColumn.svelte";
  import LabColumn from "./LabColumn.svelte";
  import PdfColumn from "./PdfColumn.svelte";
  import BoardsColumn from "./BoardsColumn.svelte";
  import BinaryColumn from "./BinaryColumn.svelte";
  import BoxStudioColumn from "./BoxStudioColumn.svelte";
  import DesignColumn from "./design/DesignColumn.svelte";
  import WikiColumn from "./wiki/WikiColumn.svelte";
  import UiBuilderColumn from "./uibuilder/UiBuilderColumn.svelte";
  import CircuitColumn from "./circuit/CircuitColumn.svelte";
  import SquirrelColumn from "./squirrel/SquirrelColumn.svelte";
  import PlansColumn from "./plans/PlansColumn.svelte";
  import AiControlsColumn from "./aicontrols/AiControlsColumn.svelte";
  import RunsColumn from "./runs/RunsColumn.svelte";
  import AssistantColumn from "./assistant/AssistantColumn.svelte";
  import AgentColumn from "./agents/AgentColumn.svelte";
  import FlowColumn from "./flow/FlowColumn.svelte";

  // Renders one column by kind. Used by the strip and by the dock.
  // `index` is the strip position, or -1 for a docked column.
  let { col, index }: { col: Column; index: number } = $props();
  const i = $derived(index);
</script>

  {#if col.kind === "terminal"}
    <section class="col" aria-label="Terminal" onfocusin={() => (app.focused = i)}><div style="height:100%" use:terminalHost={{ id: col.id, visible: i >= 0 && app.focused === i }}></div></section>
  {:else if col.kind === "editor"}
    <EditorColumn column={col} index={i} />
  {:else if col.kind === "kanban"}
    <KanbanColumn column={col} index={i} />
  {:else if col.kind === "mindmap"}
    <MindmapColumn column={col} index={i} />
  {:else if col.kind === "inspect"}
    <InspectorColumn column={col} index={i} />
  {:else if col.kind === "calendar"}
    <CalendarColumn index={i} />
  {:else if col.kind === "workbench"}
    <WorkbenchColumn column={col} index={i} />
  {:else if col.kind === "templates"}
    <TemplatesColumn index={i} />
  {:else if col.kind === "vcs"}
    <VcsColumn index={i} />
  {:else if col.kind === "remote"}
    <RemoteColumn index={i} />
  {:else if col.kind === "backups"}
  <BackupsColumn index={i} />
{:else if col.kind === "cad"}
  <CadColumn column={col} index={i} />
{:else if col.kind === "mesh"}
  <MeshColumn column={col} index={i} />
{:else if col.kind === "kicad"}
  <KicadColumn column={col} index={i} />
{:else if col.kind === "gcode"}
  <GcodeColumn column={col} index={i} />
{:else if col.kind === "chat"}
  <ChatColumn index={i} />
{:else if col.kind === "engine"}
  <EngineColumn index={i} />
{:else if col.kind === "plugins"}
  <PluginsColumn index={i} />
{:else if col.kind === "web"}
  <WebColumn index={i} />
{:else if col.kind === "keys"}
  <KeysColumn index={i} />
{:else if col.kind === "library"}
  <LibraryColumn index={i} />
{:else if col.kind === "plugin"}
  <PluginColumn path={col.path} file={col.file} index={i} />
{:else if col.kind === "claude"}
  <ClaudeColumn index={i} />
{:else if col.kind === "inventory"}
  <InventoryColumn index={i} />
{:else if col.kind === "transfers"}
  <TransfersColumn index={i} />
{:else if col.kind === "ble"}
  <BleColumn index={i} />
{:else if col.kind === "pdf"}
  <PdfColumn column={col} index={i} />
{:else if col.kind === "lab"}
  <LabColumn column={col} index={i} />
{:else if col.kind === "projvault"}
  <ProjectVaultColumn index={i} />
{:else if col.kind === "boards"}
  <BoardsColumn index={i} />
{:else if col.kind === "binary"}
  <BinaryColumn column={col} index={i} />
{:else if col.kind === "design"}
  <DesignColumn column={col} index={i} />
{:else if col.kind === "boxstudio"}
  <BoxStudioColumn column={col} index={i} />
{:else if col.kind === "wiki"}
  <WikiColumn column={col} index={i} />
{:else if col.kind === "uibuilder"}
  <UiBuilderColumn column={col} index={i} />
{:else if col.kind === "circuit"}
  <CircuitColumn column={col} index={i} />
{:else if col.kind === "squirrel"}
  <SquirrelColumn index={i} tab={col.tab} />
{:else if col.kind === "plans"}
  <PlansColumn column={col} index={i} />
{:else if col.kind === "aicontrols"}
  <AiControlsColumn column={col} index={i} />
{:else if col.kind === "runs"}
  <RunsColumn index={i} />
{:else if col.kind === "assistant"}
  <AssistantColumn index={i} />
{:else if col.kind === "flow"}
  <FlowColumn column={col} index={i} />
{:else if col.kind === "agent"}
  <AgentColumn index={i} kind={col.mode ?? "antigravity"} />
{:else if col.kind === "tasks"}
    <TasksColumn index={i} />
  {:else if col.kind === "build"}
    <BuildColumn index={i} />
  {:else if col.kind === "checks"}
    <ChecksColumn index={i} />
  {:else}
    <SettingsColumn index={i} />
  {/if}
