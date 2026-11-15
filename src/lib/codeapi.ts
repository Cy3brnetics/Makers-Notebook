// Typed wrappers for the Phase 5 commands (src-tauri/src/code.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { BuildResult } from "./api";

export interface Platform { id: string; name: string; maintainer: string; installed: string | null; latest: string | null; boards: string[] }
export interface Library { name: string; author: string; sentence: string; category: string; latest: string | null; installed: string | null; website: string }
export interface Board { name: string; fqbn: string }
export interface BoardOption { option: string; label: string; values: [string, string, boolean][] }
export interface PioProject { ini: string; default_envs: string[]; envs: { name: string; platform: string | null; board: string | null; framework: string | null }[] }
export interface Section { name: string; addr: number; size: number; class: "text" | "rodata" | "data" | "bss" | "other"; flags: string }
export interface Symbol { name: string; addr: number; size: number; kind: "func" | "object"; section: string }
export interface Elf { class: number; little_endian: boolean; machine: string; machine_id: number; entry: number; sections: Section[]; symbols: Symbol[]; summary: { flash: number; ram: number; text: number; rodata: number; data: number; bss: number } }
export interface BinaryView { path: string; bytes: number; kind: "elf" | "hex" | "bin"; elf: Elf | null; hex: { segments: [number, number][]; bytes: number; entry: number | null } | null; objdump: string | null }
export interface LspDiagnostic { line: number; character: number; end_line: number; end_character: number; severity: "error" | "warning" | "info" | "hint"; message: string; source: string | null }
export interface LspCompletion { label: string; detail: string | null; insert: string; kind: number | null }
export interface LspLocation { path: string; line: number; character: number }

export const codeApi = {
  updateIndex: () => invoke<void>("arduino_update_index"),
  coreSearch: (query: string) => invoke<Platform[]>("arduino_core_search", { query }),
  coreList: () => invoke<Platform[]>("arduino_core_list"),
  coreInstall: (id: string, remove = false) => invoke<void>("arduino_core_install", { id, remove }),
  libSearch: (query: string) => invoke<Library[]>("arduino_lib_search", { query }),
  libList: () => invoke<Library[]>("arduino_lib_list"),
  libInstall: (name: string, remove = false) => invoke<void>("arduino_lib_install", { name, remove }),
  boardsAll: () => invoke<Board[]>("arduino_boards_all"),
  boardOptions: (fqbn: string) => invoke<BoardOption[]>("arduino_board_options", { fqbn }),
  buildPlan: (action: "verify" | "upload", port: string | null) => invoke<string[]>("build_plan", { action, port }),
  buildRun: (action: "verify" | "upload", port: string | null) => invoke<BuildResult>("build_run", { action, port }),
  pioProject: () => invoke<PioProject | null>("pio_project"),
  binaryInspect: (path: string) => invoke<BinaryView>("binary_inspect", { path }),
  binaryDisassemble: (path: string, symbol: string | null) => invoke<string>("binary_disassemble", { path, symbol }),
  lspStatus: () => invoke<{ available: boolean; running: boolean; compile_db: string | null }>("lsp_status"),
  lspSync: (path: string, text: string) => invoke<void>("lsp_sync", { path, text }),
  lspClose: (path: string) => invoke<void>("lsp_close", { path }),
  lspCompletion: (path: string, line: number, character: number) => invoke<LspCompletion[]>("lsp_completion", { path, line, character }),
  lspHover: (path: string, line: number, character: number) => invoke<string | null>("lsp_hover", { path, line, character }),
  lspDefinition: (path: string, line: number, character: number) => invoke<LspLocation[]>("lsp_definition", { path, line, character }),
  lspPrepareArduino: () => invoke<string>("lsp_prepare_arduino"),
  lspStop: () => invoke<void>("lsp_stop"),
};

export const onBuildLine = (f: (l: string) => void): Promise<UnlistenFn> => listen<string>("build://line", (e) => f(e.payload));
export const onLspDiagnostics = (f: (path: string, d: LspDiagnostic[]) => void): Promise<UnlistenFn> =>
  listen<{ path: string; diagnostics: LspDiagnostic[] }>("lsp://diagnostics", (e) => f(e.payload.path, e.payload.diagnostics));

export function isBinary(path: string): boolean {
  return /\.(elf|axf|hex|ihex)$/i.test(path);
}

export function isCFamily(path: string): boolean {
  return /\.(c|cc|cpp|cxx|h|hh|hpp|hxx|ino|pde)$/i.test(path);
}
