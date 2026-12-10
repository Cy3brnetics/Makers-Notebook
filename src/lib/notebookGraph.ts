interface Node { id: string; deps: string[] }

/** A single-cell run cascades to consumers. Run all also schedules prerequisites. */
export function executionOrder(cells: Node[], start?: number): number[] {
  const ids = new Map<string, number>();
  cells.forEach((cell, i) => {
    if (ids.has(cell.id)) throw Error(`Duplicate cell id ${cell.id}`);
    ids.set(cell.id, i);
  });
  const done = new Set<number>(), visiting = new Set<number>(), order: number[] = [];
  function visit(i: number) {
    if (done.has(i)) return;
    if (visiting.has(i)) throw Error(`Dependency cycle at ${cells[i].id}`);
    visiting.add(i);
    for (const dep of cells[i].deps) {
      const j = ids.get(dep);
      if (j === undefined) throw Error(`Unknown dependency ${dep}`);
      visit(j);
    }
    visiting.delete(i);
    done.add(i);
    order.push(i);
  }
  cells.forEach((_, i) => visit(i));
  if (start === undefined) return order;
  const affected = new Set([cells[start].id]);
  return order.filter(i => {
    if (!affected.has(cells[i].id) && !cells[i].deps.some(d => affected.has(d))) return false;
    affected.add(cells[i].id);
    return true;
  });
}
