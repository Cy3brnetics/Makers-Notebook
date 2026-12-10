// Maker's Notebook UI library for React: one hand-written component per
// catalog component, styled by ui.css. Props use the catalog's names;
// set_<prop> callbacks write bound values back, on_<event> callbacks run handlers.
import { createElement, useEffect, useRef, useState } from "react";
import type { CSSProperties, ReactNode } from "react";
import { Link, useNavigate } from "react-router-dom";
import { href, PAGES } from "./schema";
import { ICONS } from "./icons";
import "./mn-elements.js";

type Fn = (v: unknown) => void;
/** The parts of React's events the library uses (compatible with React's own event types). */
type InputEv = { currentTarget: HTMLInputElement };
type SelectEv = { currentTarget: HTMLSelectElement };
type KeyEv = { key: string; currentTarget: HTMLInputElement };
export interface MnProps {
  id: string;
  cls?: string;
  style?: CSSProperties;
  children?: ReactNode;
  [prop: string]: unknown;
}

const s = (v: unknown): string => (v === null || v === undefined ? "" : Array.isArray(v) ? v.join(",") : String(v));
const n = (v: unknown): number => Number(v) || 0;
const b = (v: unknown): boolean => v === true || v === "true";
const arr = (v: unknown): string[] => (Array.isArray(v) ? v.map(String) : s(v).split(",").map((x) => x.trim()).filter(Boolean));
const call = (f: unknown, v?: unknown): void => {
  if (typeof f === "function") (f as Fn)(v);
};
const kids = (c: ReactNode): ReactNode[] => (Array.isArray(c) ? c : c === undefined || c === null ? [] : [c]);
const safe = (u: string): string => (/^\s*(javascript|vbscript|data:text\/html)/i.test(u) ? "" : u);
const cx = (...c: (string | false | undefined)[]): string => c.filter(Boolean).join(" ");

/** A value that follows its prop but can also change locally (unbound inputs). */
function useLocal<T>(v: T): [T, (x: T) => void] {
  const [x, setX] = useState<T>(v);
  useEffect(() => setX(v), [v]);
  return [x, setX];
}
function commit(p: MnProps, prop: string, event: string, v: unknown, setLocal?: (x: never) => void): void {
  if (setLocal) setLocal(v as never);
  call(p["set_" + prop], v);
  call(p["on_" + event], v);
}

/** Icons are the builder's own static SVG paths (never user text). */
function Icon({ name }: { name: string }) {
  return <svg viewBox="0 0 24 24" dangerouslySetInnerHTML={{ __html: ICONS[name] ?? ICONS.info }} />;
}

/** A shared custom element (mn-elements.js) with properties and events. */
function El(p: { tag: string; id: string; className?: string; style?: CSSProperties; attrs?: Record<string, string>; props?: Record<string, unknown>; on?: Record<string, Fn> }) {
  const ref = useRef<HTMLElement | null>(null);
  useEffect(() => {
    const el = ref.current as unknown as Record<string, unknown> | null;
    if (el && p.props) for (const k of Object.keys(p.props)) if (p.props[k] !== undefined) el[k] = p.props[k];
  });
  useEffect(() => {
    const el = ref.current;
    if (!el || !p.on) return;
    const pairs = Object.entries(p.on).map(([k, f]) => [k, (e: Event) => f((e as CustomEvent).detail)] as const);
    for (const [k, f] of pairs) el.addEventListener(k, f);
    return () => {
      for (const [k, f] of pairs) el.removeEventListener(k, f);
    };
  });
  return createElement(p.tag, { ref, id: p.id, className: p.className, style: p.style, ...p.attrs });
}

// ---- layout
export const MnPage = (p: MnProps) => (
  <section id={p.id} className={cx("mn-page", p.cls)} style={p.style} aria-label={s(p.title)}>
    {p.children}
  </section>
);
export const MnSlot = (p: MnProps) => (
  <div id={p.id} className={cx("mn-slot", p.cls)} style={p.style}>
    {p.children}
  </div>
);
export const MnStack = (p: MnProps) => (
  <div id={p.id} className={cx("mn-stack", "mn-" + s(p.direction || "column"), b(p.wrap) && "mn-wrap", p.cls)} style={p.style}>
    {p.children}
  </div>
);
export const MnGrid = (p: MnProps) => (
  <div id={p.id} className={cx("mn-grid", "mn-cols-" + s(p.columns || 2), p.cls)} style={p.style}>
    {p.children}
  </div>
);
export const MnCard = (p: MnProps) => (
  <section id={p.id} className={cx("mn-card", p.cls)} style={p.style}>
    {s(p.title) && <h3 className="mn-card-title">{s(p.title)}</h3>}
    {p.children}
  </section>
);
export const MnSection = (p: MnProps) => (
  <section id={p.id} className={cx("mn-section", p.cls)} style={p.style}>
    {s(p.title) && <h2 className="mn-section-title">{s(p.title)}</h2>}
    {s(p.subtitle) && <p className="mn-section-sub">{s(p.subtitle)}</p>}
    {p.children}
  </section>
);
export function MnTabs(p: MnProps) {
  const [i, setI] = useState(0);
  const labels = arr(p.labels);
  const c = kids(p.children);
  return (
    <div id={p.id} className={cx("mn-tabs", p.cls)} style={p.style}>
      <div role="tablist">
        {c.map((_, j) => (
          <button key={j} type="button" role="tab" aria-selected={i === j} tabIndex={i === j ? 0 : -1} onClick={() => setI(j)}>
            {labels[j] ?? "Tab " + (j + 1)}
          </button>
        ))}
      </div>
      {c.map((child, j) => (
        <div key={j} role="tabpanel" hidden={i !== j}>
          {child}
        </div>
      ))}
    </div>
  );
}
export function MnAccordion(p: MnProps) {
  const [open, setOpen] = useState<number[]>([0]);
  const labels = arr(p.labels);
  return (
    <div id={p.id} className={cx("mn-accordion", p.cls)} style={p.style}>
      {kids(p.children).map((child, j) => (
        <div key={j} className="mn-acc-item">
          <h3 className="mn-acc-h">
            <button type="button" aria-expanded={open.includes(j)} onClick={() => setOpen(open.includes(j) ? open.filter((x) => x !== j) : b(p.multiple) ? [...open, j] : [j])}>
              {labels[j] ?? "Panel " + (j + 1)}
            </button>
          </h3>
          <div className="mn-acc-panel" role="region" hidden={!open.includes(j)}>
            {child}
          </div>
        </div>
      ))}
    </div>
  );
}
export function MnModal(p: MnProps) {
  const [open, setOpen] = useLocal(b(p.open));
  if (!open) return null;
  const close = () => commit(p, "open", "close", false, setOpen);
  return (
    <div id={p.id} className={cx("mn-modal", p.cls)} role="dialog" aria-modal="true" aria-label={s(p.title)} onKeyDown={(e: { key: string }) => e.key === "Escape" && close()}>
      <div className="mn-modal-box">
        <header>
          <h3>{s(p.title)}</h3>
          <button type="button" className="mn-modal-x" aria-label="Close" onClick={close}>
            ×
          </button>
        </header>
        {p.children}
      </div>
    </div>
  );
}
export const MnForm = (p: MnProps) => (
  <form
    id={p.id}
    className={cx("mn-form", p.cls)}
    style={p.style}
    noValidate
    onSubmit={(e: { preventDefault(): void }) => {
      e.preventDefault();
      call(p.on_submit);
    }}
  >
    {p.children}
    <div className="mn-form-actions">
      <button type="submit" className="mn-button mn-primary">
        {s(p.submit_label) || "Save"}
      </button>
    </div>
  </form>
);

// ---- display
export function MnHeading(p: MnProps) {
  return createElement("h" + (s(p.level) || "2"), { id: p.id, className: cx("mn-heading", p.cls), style: p.style }, s(p.text));
}
export const MnText = (p: MnProps) => (
  <p id={p.id} className={cx("mn-text", b(p.muted) && "mn-muted", p.cls)} style={p.style}>
    {s(p.text)}
  </p>
);
export const MnImage = (p: MnProps) => <img id={p.id} className={cx("mn-image", "mn-fit-" + s(p.fit || "contain"), p.cls)} style={p.style} src={safe(s(p.src))} alt={s(p.alt)} />;
export const MnIcon = (p: MnProps) => (
  <span id={p.id} className={cx("mn-icon", p.cls)} style={p.style} role={s(p.label) ? "img" : undefined} aria-label={s(p.label) || undefined} aria-hidden={s(p.label) ? undefined : true}>
    <Icon name={s(p.name)} />
  </span>
);
export const MnDivider = (p: MnProps) => <hr id={p.id} className={cx("mn-divider", p.cls)} style={p.style} />;
export const MnSpacer = (p: MnProps) => <div id={p.id} className={cx("mn-spacer", "mn-space-" + s(p.size || "md"), p.cls)} style={p.style} aria-hidden="true" />;
export const MnGauge = (p: MnProps) => <El tag="mn-gauge" id={p.id} className={p.cls} style={p.style} attrs={{ value: s(p.value), min: s(p.min), max: s(p.max), unit: s(p.unit), decimals: s(p.decimals), label: s(p.label) }} />;
export const MnProgress = (p: MnProps) => (
  <div id={p.id} className={cx("mn-field", p.cls)} style={p.style}>
    <div className="mn-label">
      {s(p.label)} {Math.round((n(p.value) / (n(p.max) || 1)) * 100)}%
    </div>
    <progress max={n(p.max)} value={n(p.value)} aria-label={s(p.label)} />
  </div>
);
export const MnLed = (p: MnProps) => (
  <div id={p.id} className={cx("mn-led", "mn-led-" + s(p.color || "green"), b(p.value) && "mn-on", p.cls)} style={p.style}>
    <span className="mn-dot" aria-hidden="true" />
    <span>{s(p.label)}</span>
    <span className="mn-sr">{b(p.value) ? "on" : "off"}</span>
  </div>
);
export const MnReadout = (p: MnProps) => (
  <div id={p.id} className={cx("mn-readout", p.cls)} style={p.style}>
    <div className="mn-label">{s(p.label)}</div>
    <div className="mn-big" aria-live="polite">
      <span>{typeof p.value === "number" ? p.value.toFixed(n(p.decimals)) : s(p.value)}</span>
      <span className="mn-unit">{s(p.unit)}</span>
    </div>
  </div>
);
export const MnChart = (p: MnProps) => <El tag="mn-line-chart" id={p.id} className={p.cls} style={p.style} attrs={{ value: s(p.value), points: s(p.points), min: s(p.min), max: s(p.max), unit: s(p.unit), label: s(p.label) }} />;
export const MnTable = (p: MnProps) => (
  <div id={p.id} className={cx("mn-table-wrap", p.cls)} style={p.style}>
    <table className="mn-table">
      <thead>
        <tr>
          {arr(p.columns).map((c, i) => (
            <th key={i} scope="col">
              {c}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {s(p.value)
          .split("\n")
          .filter((l) => l.trim())
          .map((l, i) => (
            <tr key={i}>
              {l.split(",").map((c, j) => (
                <td key={j}>{c.trim()}</td>
              ))}
            </tr>
          ))}
      </tbody>
    </table>
  </div>
);
export const MnLog = (p: MnProps) => <El tag="mn-log" id={p.id} className={p.cls} style={p.style} attrs={{ value: s(p.value), lines: s(p.lines), label: s(p.label) }} />;
export const MnBadge = (p: MnProps) => (
  <span id={p.id} className={cx("mn-badge", "mn-tone-" + s(p.tone || "accent"), p.cls)} style={p.style}>
    {s(p.text)}
  </span>
);
export const MnChip = (p: MnProps) => (
  <span id={p.id} className={cx("mn-chip", p.cls)} style={p.style}>
    <span>{s(p.text)}</span>
    {b(p.removable) && (
      <button type="button" className="mn-chip-x" aria-label={"Remove " + s(p.text)} onClick={() => call(p.on_close, p.text)}>
        ×
      </button>
    )}
  </span>
);
export const MnAvatar = (p: MnProps) => (
  <span id={p.id} className={cx("mn-avatar", "mn-avatar-" + s(p.size || "md"), p.cls)} style={p.style} role="img" aria-label={s(p.name)}>
    {safe(s(p.src)) ? <img src={safe(s(p.src))} alt="" /> : s(p.name).split(/\s+/).filter(Boolean).slice(0, 2).map((w) => w[0].toUpperCase()).join("")}
  </span>
);
export const MnTooltip = (p: MnProps) => (
  <span id={p.id} className={cx("mn-tooltip", p.cls)} style={p.style} tabIndex={0} aria-describedby={p.id + "_tip"}>
    <span>{s(p.text)}</span>
    <span role="tooltip" id={p.id + "_tip"} className="mn-tip">
      {s(p.tip)}
    </span>
  </span>
);
export function MnAlert(p: MnProps) {
  const [shown, setShown] = useState(true);
  if (!shown) return null;
  const tone = s(p.tone || "info");
  return (
    <div id={p.id} className={cx("mn-alert", "mn-tone-" + tone, p.cls)} style={p.style} role={tone === "warn" || tone === "danger" ? "alert" : "status"}>
      <div>
        <strong>{s(p.title)}</strong>
        <p>{s(p.text)}</p>
      </div>
      {b(p.dismissible) && (
        <button
          type="button"
          className="mn-alert-x"
          aria-label="Dismiss"
          onClick={() => {
            setShown(false);
            call(p.on_close);
          }}
        >
          ×
        </button>
      )}
    </div>
  );
}
export const MnToastArea = (p: MnProps) => <div id={p.id} className={cx("mn-toasts", "mn-toasts-" + s(p.position || "bottom-right"), p.cls)} role="status" aria-live="polite" />;
export const MnEmptyState = (p: MnProps) => (
  <div id={p.id} className={cx("mn-empty", p.cls)} style={p.style}>
    <span className="mn-icon mn-empty-icon" aria-hidden="true">
      <Icon name={s(p.icon)} />
    </span>
    <h3>{s(p.title)}</h3>
    <p className="mn-muted">{s(p.text)}</p>
    {s(p.action_label) && (
      <button type="button" className="mn-button mn-primary" onClick={() => call(p.on_click)}>
        {s(p.action_label)}
      </button>
    )}
  </div>
);
export const MnMarkdown = (p: MnProps) => <El tag="mn-markdown" id={p.id} className={cx("mn-markdown", p.cls)} style={p.style} props={{ text: s(p.text) }} />;
export function MnVideoEmbed(p: MnProps) {
  const src = s(p.src).trim();
  const yt = /(?:youtube\.com\/watch\?v=|youtu\.be\/)([\w-]+)/.exec(src);
  const vm = /vimeo\.com\/(\d+)/.exec(src);
  const embed = yt ? "https://www.youtube-nocookie.com/embed/" + yt[1] : vm ? "https://player.vimeo.com/video/" + vm[1] : "";
  return (
    <div id={p.id} className={cx("mn-video", p.cls)} style={p.style}>
      {embed ? <iframe src={embed} title={s(p.title)} loading="lazy" allowFullScreen referrerPolicy="strict-origin-when-cross-origin" /> : /^https?:\/\//.test(src) ? <video src={src} controls preload="metadata" aria-label={s(p.title)} /> : null}
    </div>
  );
}
export const MnMapPlaceholder = (p: MnProps) => (
  <figure id={p.id} className={cx("mn-map", p.cls)} style={p.style}>
    <div className="mn-map-box" aria-hidden="true" />
    <figcaption>
      <strong>{s(p.label)}</strong>{" "}
      <span className="mn-muted">
        {n(p.lat)}, {n(p.lon)}
      </span>{" "}
      · <a href={"https://www.openstreetmap.org/?mlat=" + n(p.lat) + "&mlon=" + n(p.lon) + "#map=15/" + n(p.lat) + "/" + n(p.lon)} rel="noopener noreferrer">Open map</a>
    </figcaption>
  </figure>
);
export const MnBarChart = (p: MnProps) => <El tag="mn-bar-chart" id={p.id} className={p.cls} style={p.style} attrs={{ label: s(p.label), unit: s(p.unit) }} props={{ data: s(p.data) }} />;
export const MnPieChart = (p: MnProps) => <El tag="mn-pie-chart" id={p.id} className={p.cls} style={p.style} attrs={{ label: s(p.label) }} props={{ data: s(p.data) }} />;
export const MnStatTile = (p: MnProps) => (
  <div id={p.id} className={cx("mn-stat", p.cls)} style={p.style}>
    <div className="mn-label">{s(p.label)}</div>
    <div className="mn-stat-value">{s(p.value)}</div>
    <div className={"mn-stat-delta mn-trend-" + s(p.trend || "flat")}>
      <span aria-hidden="true">{s(p.trend) === "up" ? "▲" : s(p.trend) === "down" ? "▼" : "▬"}</span> {s(p.delta)}
    </div>
  </div>
);
export const MnTestimonial = (p: MnProps) => (
  <figure id={p.id} className={cx("mn-testimonial", p.cls)} style={p.style}>
    <blockquote>{s(p.quote)}</blockquote>
    <figcaption>
      <strong>{s(p.author)}</strong>
      {s(p.role) && " · " + s(p.role)}
    </figcaption>
  </figure>
);
const barLines = (t: string) =>
  t
    .split("\n")
    .filter((l) => l.trim())
    .map((l) => l.split("|").map((x) => x.trim()));
export const MnFeatureGrid = (p: MnProps) => (
  <div id={p.id} className={cx("mn-grid", "mn-cols-" + s(p.columns || 3), "mn-features", p.cls)} style={p.style}>
    {barLines(s(p.items)).map((f, i) => (
      <div key={i} className="mn-feature">
        <span className="mn-icon mn-feature-icon" aria-hidden="true">
          <Icon name={f[0] in ICONS ? f[0] : "check"} />
        </span>
        <h3>{f[1] ?? ""}</h3>
        <p className="mn-muted">{f[2] ?? ""}</p>
      </div>
    ))}
  </div>
);
export const MnPricingTable = (p: MnProps) => (
  <div id={p.id} className={cx("mn-pricing", p.cls)} style={p.style}>
    {barLines(s(p.plans)).map((pl, i) => (
      <div key={i} className={cx("mn-plan", pl[0] === s(p.highlight) && "mn-plan-hi")}>
        <h3>{pl[0]}</h3>
        <p className="mn-price">{pl[1] ?? ""}</p>
        <ul>
          {(pl[2] ?? "")
            .split(";")
            .map((x) => x.trim())
            .filter(Boolean)
            .map((x, j) => (
              <li key={j}>{x}</li>
            ))}
        </ul>
        <button type="button" className={cx("mn-button", pl[0] === s(p.highlight) ? "mn-primary" : "mn-secondary")} onClick={() => call(p.on_select, pl[0])}>
          Choose {pl[0]}
        </button>
      </div>
    ))}
  </div>
);
export function MnHero(p: MnProps) {
  const page = s(p.cta_page);
  return (
    <section id={p.id} className={cx("mn-hero", p.cls)} style={p.style}>
      <div className="mn-hero-text">
        <h1 className="mn-hero-title">{s(p.title)}</h1>
        <p className="mn-hero-sub">{s(p.subtitle)}</p>
        {s(p.cta_label) &&
          (page ? (
            <Link className="mn-button mn-primary mn-hero-cta" to={href(page)} onClick={() => call(p.on_click)}>
              {s(p.cta_label)}
            </Link>
          ) : (
            <button type="button" className="mn-button mn-primary mn-hero-cta" onClick={() => call(p.on_click)}>
              {s(p.cta_label)}
            </button>
          ))}
      </div>
      {safe(s(p.image)) && <img className="mn-hero-img" src={safe(s(p.image))} alt="" />}
    </section>
  );
}

// ---- navigation (pages come as page ids; PAGES lists title and route)
const navPages = (v: unknown) => {
  const ids = arr(v);
  return ids.length ? PAGES.filter((pg) => ids.includes(pg.id)) : PAGES.filter((pg) => !pg.hidden && !pg.path.includes(":"));
};
function NavLinks({ pages }: { pages: typeof PAGES }) {
  return (
    <>
      {pages.map((pg) => (
        <li key={pg.id}>
          <NavA id={pg.id}>{pg.title}</NavA>
        </li>
      ))}
    </>
  );
}
function NavA({ id, children }: { id: string; children: ReactNode }) {
  const here = typeof window !== "undefined" ? window.location.pathname : "";
  const to = href(id);
  return (
    <Link to={to} aria-current={here === to ? "page" : undefined}>
      {children}
    </Link>
  );
}
export function MnNavbar(p: MnProps) {
  const [open, setOpen] = useState(false);
  return (
    <nav id={p.id} className={cx("mn-navbar", open && "mn-open", p.cls)} style={p.style} aria-label="Main">
      <Link className="mn-brand" to={href(PAGES[0]?.id ?? "")}>
        {s(p.brand)}
      </Link>
      <button type="button" className="mn-nav-toggle" aria-expanded={open} aria-controls={p.id + "_links"} aria-label="Menu" onClick={() => setOpen(!open)}>
        ☰
      </button>
      <ul id={p.id + "_links"} className="mn-navlinks" onClick={() => setOpen(false)}>
        <NavLinks pages={navPages(p.pages)} />
      </ul>
    </nav>
  );
}
export const MnSidebarNav = (p: MnProps) => (
  <nav id={p.id} className={cx("mn-sidenav", p.cls)} style={p.style} aria-label={s(p.title) || "Sections"}>
    {s(p.title) && <h2 className="mn-label">{s(p.title)}</h2>}
    <ul>
      <NavLinks pages={navPages(p.pages)} />
    </ul>
  </nav>
);
export function MnTabBar(p: MnProps) {
  const icons = arr(p.icons);
  return (
    <nav id={p.id} className={cx("mn-tabbar", p.cls)} style={p.style} aria-label="Tabs">
      <ul>
        {navPages(p.pages).map((pg, i) => (
          <li key={pg.id}>
            <NavA id={pg.id}>
              <span className="mn-icon" aria-hidden="true">
                <Icon name={icons[i] ?? "home"} />
              </span>
              <span>{pg.title}</span>
            </NavA>
          </li>
        ))}
      </ul>
    </nav>
  );
}
export function MnBreadcrumb(p: MnProps) {
  const trail = arr(p.pages).length ? navPages(p.pages) : PAGES.slice(0, 1);
  const here = PAGES.find((pg) => typeof window !== "undefined" && href(pg.id) === window.location.pathname);
  const all = here && trail[trail.length - 1]?.id !== here.id ? [...trail, here] : trail;
  return (
    <nav id={p.id} className={cx("mn-breadcrumb", p.cls)} style={p.style} aria-label="Breadcrumb">
      <ol>
        {all.map((pg, i) =>
          i === all.length - 1 ? (
            <li key={pg.id} aria-current="page">
              {pg.title}
            </li>
          ) : (
            <li key={pg.id}>
              <Link to={href(pg.id)}>{pg.title}</Link>
            </li>
          ),
        )}
      </ol>
    </nav>
  );
}
export function MnLink(p: MnProps) {
  const page = s(p.page);
  if (page)
    return (
      <Link id={p.id} className={cx("mn-link", p.cls)} style={p.style} to={href(page)}>
        {s(p.text)}
      </Link>
    );
  const url = safe(s(p.url));
  return (
    <a id={p.id} className={cx("mn-link", p.cls)} style={p.style} href={url || "#"} rel={/^https?:/.test(url) ? "noopener noreferrer" : undefined}>
      {s(p.text)}
    </a>
  );
}
export const MnFooter = (p: MnProps) => (
  <div id={p.id} className={cx("mn-footer", p.cls)} style={p.style}>
    <p>{s(p.text)}</p>
    {arr(p.pages).length > 0 && (
      <ul className="mn-footer-links">
        <NavLinks pages={navPages(p.pages)} />
      </ul>
    )}
  </div>
);
export const MnMenu = (p: MnProps) => <El tag="mn-menu" id={p.id} className={cx("mn-menu", p.cls)} style={p.style} attrs={{ label: s(p.label), items: arr(p.items).join(",") }} on={{ "mn-select": (v) => call(p.on_select, v) }} />;
export function MnPagination(p: MnProps) {
  const [v, setV] = useLocal(n(p.value) || 1);
  return <El tag="mn-pagination" id={p.id} className={p.cls} style={p.style} attrs={{ value: String(v), pages: s(p.pages) }} on={{ "mn-change": (x) => commit(p, "value", "change", x, setV) }} />;
}
export const MnStepper = (p: MnProps) => (
  <ol id={p.id} className={cx("mn-stepper", p.cls)} style={p.style}>
    {arr(p.steps).map((st, i) => (
      <li key={i} className={cx("mn-step", i < n(p.value) && "mn-done", i === n(p.value) && "mn-current")} aria-current={i === n(p.value) ? "step" : undefined}>
        <span className="mn-step-n">{i + 1}</span> {st}
      </li>
    ))}
  </ol>
);

// ---- inputs
export const MnButton = (p: MnProps) => (
  <button type="button" id={p.id} className={cx("mn-button", "mn-" + s(p.variant || "primary"), p.cls)} style={p.style} disabled={b(p.disabled)} onClick={() => call(p.on_click)}>
    {s(p.label)}
  </button>
);
export function MnToggle(p: MnProps) {
  const [v, setV] = useLocal(b(p.value));
  return (
    <label id={p.id} className={cx("mn-toggle", p.cls)} style={p.style}>
      <input type="checkbox" role="switch" checked={v} onChange={(e: InputEv) => commit(p, "value", "change", e.currentTarget.checked, setV)} />
      <span className="mn-switch" aria-hidden="true" />
      <span>{s(p.label)}</span>
    </label>
  );
}
export function MnCheckbox(p: MnProps) {
  const [v, setV] = useLocal(b(p.value));
  return (
    <label id={p.id} className={cx("mn-check", p.cls)} style={p.style}>
      <input type="checkbox" checked={v} onChange={(e: InputEv) => commit(p, "value", "change", e.currentTarget.checked, setV)} />
      <span>{s(p.label)}</span>
    </label>
  );
}
export function MnSlider(p: MnProps) {
  const [v, setV] = useLocal(n(p.value));
  return (
    <div id={p.id} className={cx("mn-field", "mn-slider", p.cls)} style={p.style}>
      <label htmlFor={p.id + "_in"}>
        <span>{s(p.label)}</span> <output>{v}</output> <span>{s(p.unit)}</span>
      </label>
      <input id={p.id + "_in"} type="range" min={n(p.min)} max={n(p.max)} step={n(p.step) || 1} value={v} onChange={(e: InputEv) => setV(Number(e.currentTarget.value))} onPointerUp={(e: InputEv) => commit(p, "value", "change", Number(e.currentTarget.value))} onKeyUp={(e: KeyEv) => commit(p, "value", "change", Number(e.currentTarget.value))} />
    </div>
  );
}
export function MnNumberInput(p: MnProps) {
  const [v, setV] = useLocal(n(p.value));
  const put = (x: number) => commit(p, "value", "change", Math.min(n(p.max), Math.max(n(p.min), x)), setV);
  return (
    <div id={p.id} className={cx("mn-field", p.cls)} style={p.style}>
      <label htmlFor={p.id + "_in"}>{s(p.label)}</label>
      <div className="mn-number">
        <button type="button" aria-label="Decrease" onClick={() => put(v - (n(p.step) || 1))}>
          −
        </button>
        <input id={p.id + "_in"} type="number" inputMode="decimal" min={n(p.min)} max={n(p.max)} step={n(p.step) || 1} value={v} onChange={(e: InputEv) => setV(Number(e.currentTarget.value))} onBlur={(e: InputEv) => put(Number(e.currentTarget.value))} />
        <button type="button" aria-label="Increase" onClick={() => put(v + (n(p.step) || 1))}>
          +
        </button>
        <span className="mn-unit">{s(p.unit)}</span>
      </div>
    </div>
  );
}
function TextField(p: MnProps & { kind: string; multiline?: boolean }) {
  const [v, setV] = useLocal(s(p.value));
  const common = {
    id: p.id + "_in",
    value: v,
    placeholder: s(p.placeholder),
    onChange: (e: { currentTarget: { value: string } }) => setV(e.currentTarget.value),
    onBlur: (e: { currentTarget: { value: string } }) => commit(p, "value", "change", e.currentTarget.value),
  };
  return (
    <div id={p.id} className={cx("mn-field", p.cls)} style={p.style}>
      <label htmlFor={p.id + "_in"}>{s(p.label)}</label>
      {p.multiline ? (
        <textarea rows={n(p.rows) || 4} {...common} />
      ) : (
        <input
          type={p.kind}
          autoComplete="off"
          {...common}
          onKeyDown={(e: KeyEv) => {
            if (e.key === "Enter") commit(p, "value", "submit", e.currentTarget.value);
          }}
        />
      )}
    </div>
  );
}
export const MnTextInput = (p: MnProps) => <TextField {...p} kind={s(p.kind || "text")} />;
export const MnTextarea = (p: MnProps) => <TextField {...p} kind="text" multiline />;
export function MnSearchBox(p: MnProps) {
  const [v, setV] = useLocal(s(p.value));
  return (
    <div id={p.id} className={cx("mn-search", p.cls)} style={p.style} role="search">
      <input type="search" value={v} placeholder={s(p.placeholder)} aria-label={s(p.placeholder) || "Search"} onChange={(e: InputEv) => commit(p, "value", "change", e.currentTarget.value, setV)} onKeyDown={(e: KeyEv) => e.key === "Enter" && call(p.on_submit, v)} />
    </div>
  );
}
export function MnDatePicker(p: MnProps) {
  const [v, setV] = useLocal(s(p.value));
  return (
    <div id={p.id} className={cx("mn-field", p.cls)} style={p.style}>
      <label htmlFor={p.id + "_in"}>{s(p.label)}</label>
      <input id={p.id + "_in"} type={s(p.kind || "date")} value={v} onChange={(e: InputEv) => commit(p, "value", "change", e.currentTarget.value, setV)} />
    </div>
  );
}
export function MnSelect(p: MnProps) {
  const [v, setV] = useLocal(s(p.value));
  return (
    <div id={p.id} className={cx("mn-field", p.cls)} style={p.style}>
      <label htmlFor={p.id + "_in"}>{s(p.label)}</label>
      <select id={p.id + "_in"} value={v} onChange={(e: SelectEv) => commit(p, "value", "change", e.currentTarget.value, setV)}>
        {arr(p.options).map((o) => (
          <option key={o} value={o}>
            {o}
          </option>
        ))}
      </select>
    </div>
  );
}
export function MnRadio(p: MnProps) {
  const [v, setV] = useLocal(s(p.value));
  return (
    <fieldset id={p.id} className={cx("mn-radio", p.cls)} style={p.style}>
      <legend>{s(p.label)}</legend>
      {arr(p.options).map((o) => (
        <label key={o}>
          <input type="radio" name={p.id} value={o} checked={v === o} onChange={() => commit(p, "value", "change", o, setV)} /> <span>{o}</span>
        </label>
      ))}
    </fieldset>
  );
}
export function MnColorPicker(p: MnProps) {
  const [v, setV] = useLocal(s(p.value));
  return (
    <div id={p.id} className={cx("mn-field", p.cls)} style={p.style}>
      <label htmlFor={p.id + "_in"}>{s(p.label)}</label>
      <input id={p.id + "_in"} type="color" value={v} onChange={(e: InputEv) => commit(p, "value", "change", e.currentTarget.value, setV)} />
    </div>
  );
}
export const MnFileUpload = (p: MnProps) => (
  <div id={p.id} className={cx("mn-field", p.cls)} style={p.style}>
    <label htmlFor={p.id + "_in"}>{s(p.label)}</label>
    <input
      id={p.id + "_in"}
      type="file"
      accept={s(p.accept)}
      onChange={(e: InputEv) => {
        const f = e.currentTarget.files?.[0];
        if (f)
          void f
            .slice(0, 262144)
            .text()
            .then((t) => {
              call(p.set_value, t);
              call(p.on_change, f.name);
            });
      }}
    />
  </div>
);
export const MnJoystick = (p: MnProps) => (
  <El
    tag="mn-joystick"
    id={p.id}
    className={p.cls}
    style={p.style}
    attrs={{ mode: s(p.mode || "stick"), label: s(p.label) }}
    on={{
      "mn-change": (v) => {
        const xy = v as { x: number; y: number };
        call(p.set_x, xy.x);
        call(p.set_y, xy.y);
        call(p.on_change, xy.x + "," + xy.y);
      },
      "mn-release": () => {
        call(p.set_x, 0);
        call(p.set_y, 0);
        call(p.on_release, "0,0");
      },
    }}
  />
);
export function MnCalendarMonth(p: MnProps) {
  const [v, setV] = useLocal(s(p.value));
  return <El tag="mn-calendar" id={p.id} className={p.cls} style={p.style} attrs={{ month: s(p.month), value: v }} on={{ "mn-change": (x) => commit(p, "value", "change", x, setV) }} />;
}

// ---- data (custom elements reading the collections through window.MN_HOST)
function useGo() {
  const nav = useNavigate();
  return (page: string, params: Record<string, unknown>) => nav(href(page, params));
}
const dataAttrs = (p: MnProps, keys: string[]): Record<string, string> => Object.fromEntries(keys.map((k) => [k.replace(/_/g, "-"), arr(p[k]).length > 1 ? arr(p[k]).join(",") : s(p[k])]));
export const MnList = (p: MnProps) => {
  const go = useGo();
  return <El tag="mn-list" id={p.id} className={cx("mn-list", p.cls)} style={p.style} attrs={dataAttrs(p, ["collection", "title_field", "subtitle_field"])} props={{ rows: Array.isArray(p.rows) && p.rows.length ? p.rows : p.collection ? undefined : s(p.items).split("\n").filter((l) => l.trim()).map((l, i) => ({ id: i + 1, title: l.trim() })) }} on={{ "mn-select": (r) => (call(p.on_select, r), s(p.link_to) && go(s(p.link_to), { id: (r as { id?: unknown }).id })) }} />;
};
export const MnListItem = (p: MnProps) => {
  const body = (
    <>
      <span className="mn-icon" aria-hidden="true">
        <Icon name={s(p.icon)} />
      </span>
      <span className="mn-li-text">
        <span className="mn-li-title">{s(p.title)}</span>
        {s(p.subtitle) && <span className="mn-li-sub">{s(p.subtitle)}</span>}
      </span>
    </>
  );
  return s(p.link_to) ? (
    <Link id={p.id} className={cx("mn-list-item", "mn-clickable", p.cls)} style={p.style} to={href(s(p.link_to))} onClick={() => call(p.on_click)}>
      {body}
    </Link>
  ) : (
    <div id={p.id} className={cx("mn-list-item", p.cls)} style={p.style} onClick={() => call(p.on_click)}>
      {body}
    </div>
  );
};
export const MnCardGrid = (p: MnProps) => {
  const go = useGo();
  return <El tag="mn-card-grid" id={p.id} className={p.cls} style={p.style} attrs={dataAttrs(p, ["collection", "title_field", "text_field", "image_field", "columns"])} props={{ rows: Array.isArray(p.rows) && p.rows.length ? p.rows : undefined }} on={{ "mn-select": (r) => (call(p.on_select, r), s(p.link_to) && go(s(p.link_to), { id: (r as { id?: unknown }).id })) }} />;
};
export const MnDataTable = (p: MnProps) => {
  const go = useGo();
  return <El tag="mn-data-table" id={p.id} className={p.cls} style={p.style} attrs={{ ...dataAttrs(p, ["collection", "page_size"]), columns: arr(p.columns).join(","), searchable: String(p.searchable !== false), "link-to": "" }} props={{ rows: Array.isArray(p.rows) && p.rows.length ? p.rows : undefined }} on={{ "mn-select": (r) => (call(p.on_select, r), s(p.link_to) && go(s(p.link_to), { id: (r as { id?: unknown }).id })) }} />;
};
export const MnKanbanColumn = (p: MnProps) => <El tag="mn-kanban" id={p.id} className={p.cls} style={p.style} attrs={dataAttrs(p, ["collection", "field", "equals", "title_field", "title"])} on={{ "mn-select": (r) => call(p.on_select, r) }} />;
export const MnCollectionForm = (p: MnProps) => {
  const go = useGo();
  return <El tag="mn-record-form" id={p.id} className={p.cls} style={p.style} attrs={{ collection: s(p.collection), fields: arr(p.fields).join(","), mode: s(p.mode || "create"), "submit-label": s(p.submit_label) }} props={{ value: p.value }} on={{ "mn-submit": (r) => (call(p.set_value, r), call(p.on_submit, r), s(p.then) && go(s(p.then), { id: (r as { id?: unknown })?.id })) }} />;
};
export const MnRecordDetail = (p: MnProps) => <El tag="mn-record-detail" id={p.id} className={p.cls} style={p.style} attrs={{ collection: s(p.collection), fields: arr(p.fields).join(",") }} props={{ record: p.record }} />;
export const MnLoginForm = (p: MnProps) => <El tag="mn-login-form" id={p.id} className={p.cls} style={p.style} attrs={{ title: s(p.title), "submit-label": s(p.submit_label), signup: String(b(p.signup)) }} on={{ "mn-submit": (v) => call(p.on_submit, v) }} />;
