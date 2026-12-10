// Same list as crates/mn-squirrel/src/confirm.rs `needs_typing`.
const TYPED = new Set(["container.kill", "container.remove", "stack.down", "volume.remove", "network.remove", "volume.restore_overwrite"]);

export function needsTyping(action: string): boolean {
  return TYPED.has(action);
}

export function typedMatches(typed: string, target: string): boolean {
  return typed === target;
}
