// Canvas geometry: node boxes, port positions, Bezier wires and points along
// them (for the run pulses). World units; the viewport (pan + zoom) helpers
// are shared with the plans whiteboard (../plans/canvas).
import { inputPorts, outputPorts } from "./catalog";
import type { FlowNode } from "./types";

export const NODE_W = 220;
export const HEAD_H = 34;
export const PORT_H = 22;
export const FOOT_H = 10;

export type Pt = [number, number];
export type Cubic = [Pt, Pt, Pt, Pt];

export function nodeRows(n: FlowNode): number {
  return Math.max(inputPorts(n).length, outputPorts(n).length, 1);
}

export function nodeHeight(n: FlowNode): number {
  return HEAD_H + nodeRows(n) * PORT_H + FOOT_H;
}

export function nodeRect(n: FlowNode): { x: number; y: number; w: number; h: number } {
  return { x: n.position[0], y: n.position[1], w: NODE_W, h: nodeHeight(n) };
}

export function inPortPos(n: FlowNode, port: string): Pt {
  const i = Math.max(0, inputPorts(n).findIndex((p) => p.name === port));
  return [n.position[0], n.position[1] + HEAD_H + PORT_H * (i + 0.5)];
}

export function outPortPos(n: FlowNode, port: string): Pt {
  const i = Math.max(0, outputPorts(n).indexOf(port));
  return [n.position[0] + NODE_W, n.position[1] + HEAD_H + PORT_H * (i + 0.5)];
}

/** Control points of the wire from `a.ap` (output) to `b.bp` (input). Wires
 *  that run backwards (loop-backs) bend out and come back round. */
export function edgePoints(a: FlowNode, ap: string, b: FlowNode, bp: string): Cubic {
  const p0 = outPortPos(a, ap);
  const p3 = inPortPos(b, bp);
  return wire(p0, p3);
}

export function wire(p0: Pt, p3: Pt): Cubic {
  const dx = p3[0] - p0[0];
  const k = dx >= 0 ? Math.max(40, dx / 2) : Math.max(80, Math.abs(dx) / 2 + 40);
  return [p0, [p0[0] + k, p0[1]], [p3[0] - k, p3[1]], p3];
}

const r = (v: number) => Math.round(v * 10) / 10;

export function edgePath(c: Cubic): string {
  const [a, b, d, e] = c;
  return `M ${r(a[0])} ${r(a[1])} C ${r(b[0])} ${r(b[1])}, ${r(d[0])} ${r(d[1])}, ${r(e[0])} ${r(e[1])}`;
}

export function pointOnCubic(c: Cubic, t: number): Pt {
  const u = 1 - t;
  const w = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t];
  return [w[0] * c[0][0] + w[1] * c[1][0] + w[2] * c[2][0] + w[3] * c[3][0], w[0] * c[0][1] + w[1] * c[1][1] + w[2] * c[2][1] + w[3] * c[3][1]];
}

/** Topmost node (last drawn) under a world point. */
export function nodeAt(nodes: FlowNode[], x: number, y: number): FlowNode | undefined {
  for (let i = nodes.length - 1; i >= 0; i--) {
    const b = nodeRect(nodes[i]);
    if (x >= b.x && x <= b.x + b.w && y >= b.y && y <= b.y + b.h) return nodes[i];
  }
  return undefined;
}
