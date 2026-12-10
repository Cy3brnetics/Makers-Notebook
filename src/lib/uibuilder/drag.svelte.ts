// What is being dragged in the UI builder (palette item or existing node),
// shared by the palette, canvas and outline. Mouse uses HTML5 drag events;
// touch and pen use the pointer fallback (`pointer: true`).

export type DragItem = { kind: "new"; type: string } | { kind: "move"; id: string };

export const dragState = $state<{ item: DragItem | null; pointer: boolean; x: number; y: number }>({ item: null, pointer: false, x: 0, y: 0 });

export const DRAG_MIME = "application/x-mn-uib";

export function startDrag(e: DragEvent, item: DragItem): void {
  dragState.item = item;
  dragState.pointer = false;
  e.dataTransfer?.setData(DRAG_MIME, JSON.stringify(item));
  e.dataTransfer?.setData("text/plain", item.kind === "new" ? item.type : item.id);
  if (e.dataTransfer) e.dataTransfer.effectAllowed = item.kind === "new" ? "copy" : "move";
}

/** Pointer fallback: start after the pointer moves a few pixels; the column listens for moves and the drop. */
export function pointerDrag(e: PointerEvent, item: DragItem): void {
  if (e.pointerType === "mouse" || e.button !== 0) return;
  const sx = e.clientX;
  const sy = e.clientY;
  const move = (m: PointerEvent) => {
    if (!dragState.pointer && Math.hypot(m.clientX - sx, m.clientY - sy) > 6) {
      dragState.item = item;
      dragState.pointer = true;
    }
    if (dragState.pointer) {
      dragState.x = m.clientX;
      dragState.y = m.clientY;
    }
  };
  const up = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", up);
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", up);
}

export function endDrag(): void {
  dragState.item = null;
  dragState.pointer = false;
}
