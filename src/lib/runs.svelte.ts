// Shared state for the Runs column: "Do this as a run" from the chat seeds
// the start form (goal and model) and opens the column.
import { openSingleton } from "./state.svelte";

export const runSeed = $state<{ goal: string; model: string; nonce: number }>({ goal: "", model: "", nonce: 0 });

/** Open the Runs column with the start form filled in (nothing starts until the user clicks Start). */
export function doAsRun(goal: string, model: string): void {
  runSeed.goal = goal;
  runSeed.model = model;
  runSeed.nonce++;
  openSingleton("runs");
}
