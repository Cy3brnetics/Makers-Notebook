// Browser stand-in for @tauri-apps/api/event: an in-page event bus. The
// serial drivers and the server's serial proxy emit "serial://event" here.
export type UnlistenFn = () => void;
export interface Event<T> {
  event: string;
  id: number;
  payload: T;
}
type Handler = (e: Event<unknown>) => void;

const handlers = new Map<string, Set<Handler>>();
let nextId = 1;

export async function listen<T>(event: string, handler: (e: Event<T>) => void): Promise<UnlistenFn> {
  let set = handlers.get(event);
  if (!set) handlers.set(event, (set = new Set()));
  const h = handler as Handler;
  set.add(h);
  return () => void set.delete(h);
}

export async function once<T>(event: string, handler: (e: Event<T>) => void): Promise<UnlistenFn> {
  const un = await listen<T>(event, (e) => {
    un();
    handler(e);
  });
  return un;
}

export function emitLocal<T>(event: string, payload: T): void {
  for (const h of [...(handlers.get(event) ?? [])]) {
    try {
      h({ event, id: nextId++, payload });
    } catch (err) {
      console.error(err);
    }
  }
}

export async function emit<T>(event: string, payload?: T): Promise<void> {
  emitLocal(event, payload);
}
