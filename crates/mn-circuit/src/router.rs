//! Built-in 2-layer router: A* maze routing on a grid (0.254 mm by
//! default), 8 directions, preferred directions per layer (top horizontal,
//! bottom vertical), turn and via costs. Clearance is enforced with per
//! width-class claim maps: copper of net N claims every cell within
//! `half width + clearance` of it, and a trace centre may only cross cells
//! that are free or claimed by its own net. Nets are routed shortest first;
//! failed nets move to the front and the board is routed again (rip-up and
//! retry) for a few passes; the best pass is kept. What cannot be routed is
//! reported by name and left as ratsnest. Output is tagged `Tool { router }`.

use crate::geom::{Shape, P};
use crate::model::{Circuit, Layer, Trace, Via};
use crate::netlist::Netlist;
use crate::pcb::{copper, width_for, Copper, Kind};
use crate::Origin;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

#[derive(Debug, Clone)]
pub struct RouteOptions {
    pub passes: u32,
    /// Grid step, mm.
    pub grid: f64,
    /// Cost of a via in grid steps.
    pub via_cost: f64,
    /// Route only these nets (None = all).
    pub nets: Option<Vec<String>>,
    /// Stop after this many milliseconds (keeps the best pass so far).
    pub time_limit_ms: u64,
}

impl Default for RouteOptions {
    fn default() -> Self {
        RouteOptions {
            passes: 6,
            grid: 0.254,
            via_cost: 12.0,
            nets: None,
            time_limit_ms: 60_000,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub pass: u32,
    pub done: usize,
    pub total: usize,
    pub net: String,
    pub failed: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RouteReport {
    pub routed: Vec<String>,
    pub failed: Vec<String>,
    pub passes: u32,
    pub elapsed_ms: u64,
    pub traces: usize,
    pub vias: usize,
    pub cancelled: bool,
}

const FREE: u32 = 0;
const MULTI: u32 = u32::MAX;
const DIRS: [(i64, i64); 8] = [
    (1, 0),
    (1, -1),
    (0, -1),
    (-1, -1),
    (-1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];
const MARGIN: f64 = 0.05;

struct Grid {
    nx: usize,
    ny: usize,
    g: f64,
    /// [class * 2 + layer][cell] claim maps.
    occ: Vec<Vec<u32>>,
    /// Inflation radius of each class (traces of each width, then vias).
    radius: Vec<f64>,
    /// Copper radius of a via.
    via_r: f64,
}

impl Grid {
    fn cells(&self) -> usize {
        self.nx * self.ny
    }
    fn cell_of(&self, p: P) -> (usize, usize) {
        (
            ((p[0] / self.g).round().max(0.0) as usize).min(self.nx - 1),
            ((p[1] / self.g).round().max(0.0) as usize).min(self.ny - 1),
        )
    }
    fn centre(&self, x: usize, y: usize) -> P {
        [x as f64 * self.g, y as f64 * self.g]
    }
    fn claim_shape(&mut self, s: &Shape, layers: &[Layer], net: u32) {
        let bb = s.bbox();
        for k in 0..self.radius.len() {
            let r = self.radius[k];
            let x0 = (((bb[0] - r) / self.g).floor().max(0.0)) as usize;
            let y0 = (((bb[1] - r) / self.g).floor().max(0.0)) as usize;
            let x1 = (((bb[2] + r) / self.g).ceil() as usize).min(self.nx - 1);
            let y1 = (((bb[3] + r) / self.g).ceil() as usize).min(self.ny - 1);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    if s.point_dist(self.centre(x, y)) <= r {
                        for l in layers {
                            let m = &mut self.occ[k * 2 + l.idx()][y * self.nx + x];
                            if *m == FREE {
                                *m = net;
                            } else if *m != net {
                                *m = MULTI;
                            }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
struct NetJob {
    name: String,
    id: u32,
    class: usize,
    width: f64,
    /// Pads: centre, layers, shape.
    pads: Vec<(P, Vec<Layer>, Shape)>,
    length: f64,
}

#[derive(Clone, Default)]
struct Routed {
    traces: Vec<(String, Layer, f64, Vec<P>)>,
    vias: Vec<(String, P)>,
}

#[derive(PartialEq)]
struct Node(f32, u32);
impl Eq for Node {}
impl Ord for Node {
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.partial_cmp(&self.0)
            .unwrap_or(Ordering::Equal)
            .then(o.1.cmp(&self.1))
    }
}
impl PartialOrd for Node {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

struct Search {
    gen: Vec<u32>,
    cost: Vec<f32>,
    from: Vec<u32>,
    cur: u32,
}

/// Route the board. `progress` is called after every net; return false to cancel.
pub fn autoroute(
    c: &mut Circuit,
    opts: &RouteOptions,
    progress: &mut dyn FnMut(&Progress) -> bool,
) -> RouteReport {
    let start = std::time::Instant::now();
    let tool = Origin::tool("router");
    let mut report = RouteReport::default();
    let Some(board) = c.pcb.board.clone() else {
        report.failed = c.netlist().nets.iter().map(|n| n.name.clone()).collect();
        return report;
    };
    // Earlier router output is replaced; everything else stays as an obstacle.
    c.pcb.traces.retain(|t| t.origin != tool);
    c.pcb.vias.retain(|v| v.origin != tool);
    let n: Netlist = c.netlist();
    let rules = c.pcb.rules.clone();
    let cu: Vec<Copper> = copper(c, &n);

    // Jobs.
    let mut widths: Vec<f64> = Vec::new();
    let mut jobs: Vec<NetJob> = Vec::new();
    for (i, net) in n.nets.iter().enumerate() {
        if let Some(only) = &opts.nets {
            if !only.contains(&net.name) {
                continue;
            }
        }
        let mut pads: Vec<(P, Vec<Layer>, Shape)> = Vec::new();
        for x in cu
            .iter()
            .filter(|x| x.kind == Kind::Pad && x.net == net.name)
        {
            let ctr = crate::pcb::centre(&x.shape);
            if pads.iter().any(|p| crate::geom::dist(p.0, ctr) < 1e-6) {
                continue;
            }
            pads.push((
                ctr,
                x.layer
                    .map(|l| vec![l])
                    .unwrap_or_else(|| vec![Layer::Top, Layer::Bottom]),
                x.shape.clone(),
            ));
        }
        if pads.len() < 2 {
            continue;
        }
        let w = width_for(c, &n, &net.name);
        let class = match widths.iter().position(|x| (x - w).abs() < 1e-9) {
            Some(k) => k,
            None => {
                widths.push(w);
                widths.len() - 1
            }
        };
        let length = mst_length(&pads.iter().map(|p| p.0).collect::<Vec<_>>());
        jobs.push(NetJob {
            name: net.name.clone(),
            id: i as u32 + 1,
            class,
            width: w,
            pads,
            length,
        });
    }
    let name_id: HashMap<String, u32> = jobs.iter().map(|j| (j.name.clone(), j.id)).collect();
    jobs.sort_by(|a, b| {
        a.length
            .partial_cmp(&b.length)
            .unwrap()
            .then(a.name.cmp(&b.name))
    });
    let mut radius: Vec<f64> = widths
        .iter()
        .map(|w| w / 2.0 + rules.clearance + MARGIN)
        .collect();
    radius.push(rules.via_diameter / 2.0 + rules.clearance + MARGIN);
    let via_class = radius.len() - 1;
    let g = opts.grid;
    let nx = (board.w / g).ceil() as usize + 1;
    let ny = (board.h / g).ceil() as usize + 1;
    let total = jobs.len();

    // Fixed copper and the board edge, rasterised once.
    let via_r = rules.via_diameter / 2.0;
    let mut base = Grid {
        nx,
        ny,
        g,
        occ: vec![vec![FREE; nx * ny]; radius.len() * 2],
        radius: radius.clone(),
        via_r,
    };
    for x in &cu {
        let id = name_id.get(&x.net).copied().unwrap_or(MULTI);
        let layers: Vec<Layer> = x
            .layer
            .map(|l| vec![l])
            .unwrap_or_else(|| vec![Layer::Top, Layer::Bottom]);
        base.claim_shape(&x.shape, &layers, id);
    }
    for k in 0..radius.len() {
        let half = if k == via_class {
            rules.via_diameter / 2.0
        } else {
            widths[k] / 2.0
        };
        let keep = rules.edge_clearance + half + MARGIN;
        for y in 0..ny {
            for xx in 0..nx {
                let p = base.centre(xx, y);
                if p[0] < keep || p[1] < keep || p[0] > board.w - keep || p[1] > board.h - keep {
                    for l in 0..2 {
                        base.occ[k * 2 + l][y * nx + xx] = MULTI;
                    }
                }
            }
        }
    }

    let mut search = Search {
        gen: vec![0; nx * ny * 2 * 9],
        cost: vec![0.0; nx * ny * 2 * 9],
        from: vec![u32::MAX; nx * ny * 2 * 9],
        cur: 0,
    };
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    let mut best: Option<(Vec<String>, HashMap<String, Routed>)> = None;
    let mut passes = 0;
    'passes: for pass in 0..opts.passes.max(1) {
        passes = pass + 1;
        let mut grid = Grid {
            nx,
            ny,
            g,
            occ: base.occ.clone(),
            radius: radius.clone(),
            via_r,
        };
        let mut failed = Vec::new();
        let mut routed: HashMap<String, Routed> = HashMap::new();
        let swap = pass % 2 == 1;
        for (done, &ji) in order.iter().enumerate() {
            let job = &jobs[ji];
            let (ok, r) = route_net(&mut grid, &mut search, job, via_class, opts, swap);
            if !ok {
                failed.push(job.name.clone());
            }
            routed.insert(job.name.clone(), r);
            let keep_going = progress(&Progress {
                pass: pass + 1,
                done: done + 1,
                total,
                net: job.name.clone(),
                failed: failed.len(),
            });
            if !keep_going {
                report.cancelled = true;
                if best
                    .as_ref()
                    .map(|b| failed.len() < b.0.len())
                    .unwrap_or(true)
                {
                    best = Some((failed.clone(), routed.clone()));
                }
                break 'passes;
            }
        }
        let better = best
            .as_ref()
            .map(|b| failed.len() < b.0.len())
            .unwrap_or(true);
        if better {
            best = Some((failed.clone(), routed));
        }
        if failed.is_empty() || start.elapsed().as_millis() as u64 > opts.time_limit_ms {
            break;
        }
        // Rip up and retry: the nets that failed go first next time.
        let mut next: Vec<usize> = order
            .iter()
            .copied()
            .filter(|i| failed.contains(&jobs[*i].name))
            .collect();
        next.extend(
            order
                .iter()
                .copied()
                .filter(|i| !failed.contains(&jobs[*i].name)),
        );
        order = next;
    }
    let (failed, routed) = best.unwrap_or_default();
    let mut names: Vec<&String> = routed.keys().collect();
    names.sort();
    for name in names {
        let r = &routed[name];
        for (net, layer, w, pts) in &r.traces {
            let id = Circuit::next_id("t", c.pcb.traces.iter().map(|t| t.id.as_str()));
            c.pcb.traces.push(Trace {
                id,
                net: net.clone(),
                layer: *layer,
                w: *w,
                pts: pts
                    .iter()
                    .map(|p| [crate::geom::r3(p[0]), crate::geom::r3(p[1])])
                    .collect(),
                origin: tool.clone(),
                edited: None,
            });
        }
        for (net, at) in &r.vias {
            let id = Circuit::next_id("v", c.pcb.vias.iter().map(|v| v.id.as_str()));
            c.pcb.vias.push(Via {
                id,
                net: net.clone(),
                at: [crate::geom::r3(at[0]), crate::geom::r3(at[1])],
                d: rules.via_diameter,
                drill: rules.via_drill,
                origin: tool.clone(),
            });
        }
    }
    let mut ok: Vec<String> = jobs
        .iter()
        .map(|j| j.name.clone())
        .filter(|n| !failed.contains(n))
        .collect();
    ok.sort();
    let mut failed = failed;
    failed.sort();
    report.routed = ok;
    report.failed = failed;
    report.passes = passes;
    report.traces = c.pcb.traces.iter().filter(|t| t.origin == tool).count();
    report.vias = c.pcb.vias.iter().filter(|v| v.origin == tool).count();
    report.elapsed_ms = start.elapsed().as_millis() as u64;
    report
}

fn mst_length(p: &[P]) -> f64 {
    if p.len() < 2 {
        return 0.0;
    }
    let mut done = vec![false; p.len()];
    let mut d = vec![f64::INFINITY; p.len()];
    d[0] = 0.0;
    let mut total = 0.0;
    for _ in 0..p.len() {
        let i = (0..p.len())
            .filter(|i| !done[*i])
            .min_by(|a, b| d[*a].partial_cmp(&d[*b]).unwrap())
            .unwrap();
        done[i] = true;
        total += d[i];
        for j in 0..p.len() {
            if !done[j] {
                d[j] = d[j].min(crate::geom::dist(p[i], p[j]));
            }
        }
    }
    total
}

/// Route one net as a growing tree; true when every pad was reached.
fn route_net(
    grid: &mut Grid,
    s: &mut Search,
    job: &NetJob,
    via_class: usize,
    opts: &RouteOptions,
    swap: bool,
) -> (bool, Routed) {
    let cells = grid.cells();
    let mut mark: Vec<bool> = vec![false; cells * 2];
    let mut pad_cell: HashMap<usize, P> = HashMap::new();
    let mut out = Routed::default();
    let mut connected = vec![false; job.pads.len()];
    let mark_pad =
        |grid: &Grid, mark: &mut Vec<bool>, pad_cell: &mut HashMap<usize, P>, i: usize| {
            let (ctr, layers, shape) = &job.pads[i];
            let bb = shape.bbox();
            let (cx, cy) = grid.cell_of(*ctr);
            let mut list = vec![(cx, cy)];
            let x0 = ((bb[0] / grid.g).floor().max(0.0)) as usize;
            let y0 = ((bb[1] / grid.g).floor().max(0.0)) as usize;
            let x1 = ((bb[2] / grid.g).ceil() as usize).min(grid.nx - 1);
            let y1 = ((bb[3] / grid.g).ceil() as usize).min(grid.ny - 1);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    if shape.point_dist(grid.centre(x, y)) <= 0.0 {
                        list.push((x, y));
                    }
                }
            }
            for (x, y) in list {
                for l in layers {
                    let k = l.idx() * cells + y * grid.nx + x;
                    mark[k] = true;
                    pad_cell.insert(k, *ctr);
                }
            }
        };
    // Start from the pad nearest the others' centroid.
    let n = job.pads.len() as f64;
    let cen = [
        job.pads.iter().map(|p| p.0[0]).sum::<f64>() / n,
        job.pads.iter().map(|p| p.0[1]).sum::<f64>() / n,
    ];
    let first = (0..job.pads.len())
        .min_by(|a, b| {
            crate::geom::dist(job.pads[*a].0, cen)
                .partial_cmp(&crate::geom::dist(job.pads[*b].0, cen))
                .unwrap()
        })
        .unwrap();
    connected[first] = true;
    mark_pad(grid, &mut mark, &mut pad_cell, first);
    let mut targets: Vec<P> = vec![job.pads[first].0];
    let mut all_ok = true;
    loop {
        // Nearest unconnected pad.
        let next = (0..job.pads.len())
            .filter(|i| !connected[*i])
            .min_by(|a, b| {
                let da = targets
                    .iter()
                    .map(|t| crate::geom::dist(*t, job.pads[*a].0))
                    .fold(f64::INFINITY, f64::min);
                let db = targets
                    .iter()
                    .map(|t| crate::geom::dist(*t, job.pads[*b].0))
                    .fold(f64::INFINITY, f64::min);
                da.partial_cmp(&db).unwrap().then(a.cmp(b))
            });
        let Some(i) = next else { break };
        connected[i] = true;
        match astar(grid, s, job, i, &mark, &targets, via_class, opts, swap) {
            Some(path) => {
                // Geometry: runs per layer, vias at layer changes.
                let (ctr, _, _) = &job.pads[i];
                let mut runs: Vec<(Layer, Vec<P>)> = Vec::new();
                let mut vias: Vec<P> = Vec::new();
                for (k, &(l, cell)) in path.iter().enumerate() {
                    let p = grid.centre(cell % grid.nx, cell / grid.nx);
                    match runs.last_mut() {
                        Some((rl, pts)) if *rl == l => pts.push(p),
                        _ => {
                            if k > 0 {
                                vias.push(p);
                            }
                            runs.push((l, vec![p]));
                        }
                    }
                }
                // Exact pad centres at the ends.
                if let Some((_, pts)) = runs.first_mut() {
                    pts.insert(0, *ctr);
                }
                let (ll, lc) = *path.last().unwrap();
                if let Some(end) = pad_cell.get(&(ll.idx() * cells + lc)) {
                    if let Some((_, pts)) = runs.last_mut() {
                        pts.push(*end);
                    }
                }
                for (l, pts) in runs {
                    let pts = simplify(pts);
                    if pts.len() < 2 {
                        continue;
                    }
                    for w in pts.windows(2) {
                        grid.claim_shape(
                            &Shape::Capsule {
                                a: w[0],
                                b: w[1],
                                r: job.width / 2.0,
                            },
                            &[l],
                            job.id,
                        );
                    }
                    out.traces.push((job.name.clone(), l, job.width, pts));
                }
                for v in vias {
                    let r = grid.via_r;
                    grid.claim_shape(
                        &Shape::Capsule { a: v, b: v, r },
                        &[Layer::Top, Layer::Bottom],
                        job.id,
                    );
                    out.vias.push((job.name.clone(), v));
                }
                for &(l, cell) in &path {
                    mark[l.idx() * cells + cell] = true;
                }
                mark_pad(grid, &mut mark, &mut pad_cell, i);
                targets.push(job.pads[i].0);
                for (k, &(_, cell)) in path.iter().enumerate() {
                    if k % 8 == 0 {
                        targets.push(grid.centre(cell % grid.nx, cell / grid.nx));
                    }
                }
            }
            None => all_ok = false,
        }
    }
    (all_ok, out)
}

fn simplify(pts: Vec<P>) -> Vec<P> {
    let mut out: Vec<P> = Vec::new();
    for p in pts {
        if let Some(l) = out.last() {
            if crate::geom::dist(*l, p) < 1e-9 {
                continue;
            }
        }
        if out.len() >= 2 {
            let a = out[out.len() - 2];
            let b = out[out.len() - 1];
            let cr = (b[0] - a[0]) * (p[1] - b[1]) - (b[1] - a[1]) * (p[0] - b[0]);
            let dot = (b[0] - a[0]) * (p[0] - b[0]) + (b[1] - a[1]) * (p[1] - b[1]);
            if cr.abs() < 1e-9 && dot > 0.0 {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn astar(
    grid: &Grid,
    s: &mut Search,
    job: &NetJob,
    pad: usize,
    mark: &[bool],
    targets: &[P],
    via_class: usize,
    opts: &RouteOptions,
    swap: bool,
) -> Option<Vec<(Layer, usize)>> {
    let (nx, ny) = (grid.nx, grid.ny);
    let cells = nx * ny;
    let net = job.id;
    let class = job.class;
    s.cur = s.cur.wrapping_add(1);
    if s.cur == 0 {
        s.gen.iter_mut().for_each(|g| *g = 0);
        s.cur = 1;
    }
    let gen = s.cur;
    let free = |l: usize, cell: usize| -> bool {
        let m = grid.occ[class * 2 + l][cell];
        m == FREE || m == net
    };
    let via_ok = |cell: usize| -> bool {
        (0..2).all(|l| {
            let m = grid.occ[via_class * 2 + l][cell];
            m == FREE || m == net
        })
    };
    let tcells: Vec<(f64, f64)> = targets
        .iter()
        .map(|t| (t[0] / grid.g, t[1] / grid.g))
        .collect();
    let h = |x: usize, y: usize| -> f32 {
        let mut best = f64::INFINITY;
        for (tx, ty) in &tcells {
            let dx = (x as f64 - tx).abs();
            let dy = (y as f64 - ty).abs();
            let d = dx.max(dy) + (std::f64::consts::SQRT_2 - 1.0) * dx.min(dy);
            best = best.min(d);
        }
        best as f32
    };
    let state = |l: usize, cell: usize, d: usize| (l * cells + cell) * 9 + d;
    let mut heap = BinaryHeap::new();
    let (ctr, layers, shape) = &job.pads[pad];
    let (cx, cy) = grid.cell_of(*ctr);
    let mut starts = vec![cy * nx + cx];
    let bb = shape.bbox();
    for y in ((bb[1] / grid.g).floor().max(0.0) as usize)
        ..=((bb[3] / grid.g).ceil() as usize).min(ny - 1)
    {
        for x in ((bb[0] / grid.g).floor().max(0.0) as usize)
            ..=((bb[2] / grid.g).ceil() as usize).min(nx - 1)
        {
            if shape.point_dist(grid.centre(x, y)) <= 0.0 && (y * nx + x) != starts[0] {
                starts.push(y * nx + x);
            }
        }
    }
    let start_set: std::collections::HashSet<usize> = starts.iter().copied().collect();
    for l in layers {
        let li = l.idx();
        for (k, &cell) in starts.iter().enumerate() {
            let st = state(li, cell, 8);
            s.gen[st] = gen;
            // Leaving from the centre is free; other pad cells cost their distance.
            let c0 = if k == 0 {
                0.0
            } else {
                (crate::geom::dist(grid.centre(cell % nx, cell / nx), *ctr) / grid.g) as f32
            };
            s.cost[st] = c0;
            s.from[st] = u32::MAX;
            heap.push(Node(c0 + h(cell % nx, cell / nx), st as u32));
        }
    }
    let sq2 = std::f32::consts::SQRT_2;
    let mut found: Option<usize> = None;
    let mut expanded = 0usize;
    while let Some(Node(_, st)) = heap.pop() {
        let st = st as usize;
        let d = st % 9;
        let lc = st / 9;
        let l = lc / cells;
        let cell = lc % cells;
        let g0 = s.cost[st];
        expanded += 1;
        if expanded > 3_000_000 {
            break;
        }
        if mark[l * cells + cell] && !start_set.contains(&cell) {
            found = Some(st);
            break;
        }
        let (x, y) = ((cell % nx) as i64, (cell / nx) as i64);
        // Preferred direction: top horizontal, bottom vertical (swapped on alternate passes).
        let horiz_layer = if swap { 1 } else { 0 };
        for (nd, (dx, dy)) in DIRS.iter().enumerate() {
            let (xx, yy) = (x + dx, y + dy);
            if xx < 0 || yy < 0 || xx >= nx as i64 || yy >= ny as i64 {
                continue;
            }
            let ncell = yy as usize * nx + xx as usize;
            let target = mark[l * cells + ncell];
            if !target && !free(l, ncell) && !start_set.contains(&ncell) {
                continue;
            }
            if *dx != 0 && *dy != 0 {
                let a = (y as usize) * nx + xx as usize;
                let b = yy as usize * nx + x as usize;
                let ok = |c: usize| free(l, c) || mark[l * cells + c] || start_set.contains(&c);
                if !ok(a) || !ok(b) {
                    continue;
                }
            }
            let mut step: f32 = if *dx != 0 && *dy != 0 { sq2 } else { 1.0 };
            let horizontal = *dy == 0;
            let vertical = *dx == 0;
            if (l == horiz_layer && vertical) || (l != horiz_layer && horizontal) {
                step *= 1.6;
            }
            if d != 8 {
                let diff = (nd as i64 - d as i64).rem_euclid(8);
                let turn = diff.min(8 - diff);
                step += match turn {
                    0 => 0.0,
                    1 => 0.3,
                    2 => 1.2,
                    3 => 4.0,
                    _ => continue,
                };
            }
            let ns = state(l, ncell, nd);
            let ng = g0 + step;
            if s.gen[ns] != gen || ng < s.cost[ns] {
                s.gen[ns] = gen;
                s.cost[ns] = ng;
                s.from[ns] = st as u32;
                heap.push(Node(ng + h(xx as usize, yy as usize), ns as u32));
            }
        }
        // Via.
        let ol = 1 - l;
        if layer_ok(job, pad, ol, &start_set, cell)
            && via_ok(cell)
            && (free(ol, cell) || mark[ol * cells + cell])
        {
            let ns = state(ol, cell, 8);
            let ng = g0 + opts.via_cost as f32;
            if s.gen[ns] != gen || ng < s.cost[ns] {
                s.gen[ns] = gen;
                s.cost[ns] = ng;
                s.from[ns] = st as u32;
                heap.push(Node(ng + h(x as usize, y as usize), ns as u32));
            }
        }
    }
    let mut st = found?;
    let mut path = Vec::new();
    loop {
        let lc = st / 9;
        path.push((
            if lc / cells == 0 {
                Layer::Top
            } else {
                Layer::Bottom
            },
            lc % cells,
        ));
        let f = s.from[st];
        if f == u32::MAX {
            break;
        }
        st = f as usize;
    }
    path.reverse();
    // Drop leading pad cells other than the last one before leaving the pad.
    Some(path)
}

/// Vias are not placed inside the start pad (THT pads already span both layers).
fn layer_ok(
    job: &NetJob,
    pad: usize,
    _ol: usize,
    start: &std::collections::HashSet<usize>,
    cell: usize,
) -> bool {
    let _ = (job, pad);
    !start.contains(&cell)
}
