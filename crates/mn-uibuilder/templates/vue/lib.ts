// Maker's Notebook UI library for Vue 3: one hand-written component per
// catalog component (render functions), styled by ui.css. Props use the
// catalog's names; set_<prop> callbacks write bound values back, on_<event>
// callbacks run handlers.
import { defineComponent, h, ref, watch } from "vue";
import type { Ref, VNode } from "vue";
import { RouterLink, useRouter } from "vue-router";
import { href, PAGES } from "./schema";
import { ICONS } from "./icons";
import "./mn-elements.js";

type P = Record<string, unknown>;
type Slots = { default?: () => VNode[] };
const s = (v: unknown): string => (v === null || v === undefined ? "" : Array.isArray(v) ? v.join(",") : String(v));
const n = (v: unknown): number => Number(v) || 0;
const b = (v: unknown): boolean => v === true || v === "true";
const arr = (v: unknown): string[] => (Array.isArray(v) ? v.map(String) : s(v).split(",").map((x) => x.trim()).filter(Boolean));
const call = (f: unknown, v?: unknown): void => {
  if (typeof f === "function") (f as (v: unknown) => void)(v);
};
const safe = (u: string): string => (/^\s*(javascript|vbscript|data:text\/html)/i.test(u) ? "" : u);
const cx = (...c: (string | false | undefined)[]): string => c.filter(Boolean).join(" ");
const base = (p: P, cls: string) => ({ id: s(p.id), class: cx(cls, s(p.cls)), style: p.style as string | undefined });
const kids = (slots: Slots): VNode[] => (slots.default ? slots.default().flatMap((v) => (Array.isArray(v.children) && typeof v.type === "symbol" ? (v.children as VNode[]) : [v])) : []);

/** A component from a render function of (props, slots, local state). */
function C(render: (p: P, slots: Slots, local: Ref<unknown>) => VNode | VNode[] | null, valueProp = "value") {
  return defineComponent({
    inheritAttrs: false,
    setup(_: unknown, { attrs, slots }: { attrs: Record<string, unknown>; slots: Record<string, unknown> }) {
      const local = ref<unknown>(attrs[valueProp]);
      watch(
        () => attrs[valueProp],
        (v: unknown) => (local.value = v),
      );
      return () => render(attrs as P, slots as Slots, local);
    },
  });
}
function commit(p: P, prop: string, event: string, v: unknown, local?: Ref<unknown>): void {
  if (local) local.value = v;
  call(p["set_" + prop], v);
  call(p["on_" + event], v);
}
/** Icons are the builder's own static SVG paths (never user text). */
const icon = (name: string) => h("svg", { viewBox: "0 0 24 24", innerHTML: ICONS[name] ?? ICONS.info });
/** A shared custom element (mn-elements.js): attributes, properties and events. */
const el = (tag: string, p: P, cls: string, attrs: Record<string, string>, props: Record<string, unknown> = {}, on: Record<string, (v: unknown) => void> = {}) => {
  const data: Record<string, unknown> = { ...base(p, cls), ...attrs };
  for (const [k, v] of Object.entries(props)) if (v !== undefined) data["." + k] = v;
  for (const [k, f] of Object.entries(on)) data["on" + k[0].toUpperCase() + k.slice(1)] = (e: Event) => f((e as CustomEvent).detail);
  return h(tag, data);
};

// ---- layout
export const MnPage = C((p, sl) => h("section", { ...base(p, "mn-page"), "aria-label": s(p.title) }, kids(sl)));
export const MnSlot = C((p, sl) => h("div", base(p, "mn-slot"), kids(sl)));
export const MnStack = C((p, sl) => h("div", base(p, cx("mn-stack", "mn-" + s(p.direction || "column"), b(p.wrap) && "mn-wrap")), kids(sl)));
export const MnGrid = C((p, sl) => h("div", base(p, "mn-grid mn-cols-" + s(p.columns || 2)), kids(sl)));
export const MnCard = C((p, sl) => h("section", base(p, "mn-card"), [s(p.title) ? h("h3", { class: "mn-card-title" }, s(p.title)) : null, ...kids(sl)]));
export const MnSection = C((p, sl) => h("section", base(p, "mn-section"), [s(p.title) ? h("h2", { class: "mn-section-title" }, s(p.title)) : null, s(p.subtitle) ? h("p", { class: "mn-section-sub" }, s(p.subtitle)) : null, ...kids(sl)]));
export const MnTabs = C((p, sl, st) => {
  const i = n(st.value);
  const c = kids(sl);
  const labels = arr(p.labels);
  return h("div", base(p, "mn-tabs"), [
    h("div", { role: "tablist" }, c.map((_, j) => h("button", { type: "button", role: "tab", "aria-selected": String(i === j), tabindex: i === j ? 0 : -1, onClick: () => (st.value = j) }, labels[j] ?? "Tab " + (j + 1)))),
    ...c.map((child, j) => h("div", { role: "tabpanel", hidden: i !== j }, [child])),
  ]);
}, "__tab");
export const MnAccordion = C((p, sl, st) => {
  const open = (st.value as number[] | undefined) ?? [0];
  const labels = arr(p.labels);
  return h(
    "div",
    base(p, "mn-accordion"),
    kids(sl).map((child, j) =>
      h("div", { class: "mn-acc-item" }, [
        h("h3", { class: "mn-acc-h" }, [h("button", { type: "button", "aria-expanded": String(open.includes(j)), onClick: () => (st.value = open.includes(j) ? open.filter((x) => x !== j) : b(p.multiple) ? [...open, j] : [j]) }, labels[j] ?? "Panel " + (j + 1))]),
        h("div", { class: "mn-acc-panel", role: "region", hidden: !open.includes(j) }, [child]),
      ]),
    ),
  );
}, "__open");
export const MnModal = C((p, sl, st) => {
  if (!b(st.value)) return null;
  const close = () => commit(p, "open", "close", false, st);
  return h("div", { ...base(p, "mn-modal"), role: "dialog", "aria-modal": "true", "aria-label": s(p.title), onKeydown: (e: KeyboardEvent) => e.key === "Escape" && close() }, [
    h("div", { class: "mn-modal-box" }, [h("header", [h("h3", s(p.title)), h("button", { type: "button", class: "mn-modal-x", "aria-label": "Close", onClick: close }, "×")]), ...kids(sl)]),
  ]);
}, "open");
export const MnForm = C((p, sl) =>
  h("form", { ...base(p, "mn-form"), novalidate: true, onSubmit: (e: Event) => (e.preventDefault(), call(p.on_submit)) }, [...kids(sl), h("div", { class: "mn-form-actions" }, [h("button", { type: "submit", class: "mn-button mn-primary" }, s(p.submit_label) || "Save")])]),
);

// ---- display
export const MnHeading = C((p) => h("h" + (s(p.level) || "2"), base(p, "mn-heading"), s(p.text)));
export const MnText = C((p) => h("p", base(p, cx("mn-text", b(p.muted) && "mn-muted")), s(p.text)));
export const MnImage = C((p) => h("img", { ...base(p, "mn-image mn-fit-" + s(p.fit || "contain")), src: safe(s(p.src)), alt: s(p.alt) }));
export const MnIcon = C((p) => h("span", { ...base(p, "mn-icon"), role: s(p.label) ? "img" : undefined, "aria-label": s(p.label) || undefined, "aria-hidden": s(p.label) ? undefined : "true" }, [icon(s(p.name))]));
export const MnDivider = C((p) => h("hr", base(p, "mn-divider")));
export const MnSpacer = C((p) => h("div", { ...base(p, "mn-spacer mn-space-" + s(p.size || "md")), "aria-hidden": "true" }));
export const MnGauge = C((p) => el("mn-gauge", p, "", { value: s(p.value), min: s(p.min), max: s(p.max), unit: s(p.unit), decimals: s(p.decimals), label: s(p.label) }));
export const MnProgress = C((p) => h("div", base(p, "mn-field"), [h("div", { class: "mn-label" }, s(p.label) + " " + Math.round((n(p.value) / (n(p.max) || 1)) * 100) + "%"), h("progress", { max: n(p.max), value: n(p.value), "aria-label": s(p.label) })]));
export const MnLed = C((p) => h("div", base(p, cx("mn-led", "mn-led-" + s(p.color || "green"), b(p.value) && "mn-on")), [h("span", { class: "mn-dot", "aria-hidden": "true" }), h("span", s(p.label)), h("span", { class: "mn-sr" }, b(p.value) ? "on" : "off")]));
export const MnReadout = C((p) => h("div", base(p, "mn-readout"), [h("div", { class: "mn-label" }, s(p.label)), h("div", { class: "mn-big", "aria-live": "polite" }, [h("span", typeof p.value === "number" ? p.value.toFixed(n(p.decimals)) : s(p.value)), h("span", { class: "mn-unit" }, s(p.unit))])]));
export const MnChart = C((p) => el("mn-line-chart", p, "", { value: s(p.value), points: s(p.points), min: s(p.min), max: s(p.max), unit: s(p.unit), label: s(p.label) }));
export const MnTable = C((p) =>
  h("div", base(p, "mn-table-wrap"), [
    h("table", { class: "mn-table" }, [
      h("thead", [h("tr", arr(p.columns).map((c) => h("th", { scope: "col" }, c)))]),
      h(
        "tbody",
        s(p.value)
          .split("\n")
          .filter((l) => l.trim())
          .map((l) => h("tr", l.split(",").map((c) => h("td", c.trim())))),
      ),
    ]),
  ]),
);
export const MnLog = C((p) => el("mn-log", p, "", { value: s(p.value), lines: s(p.lines), label: s(p.label) }));
export const MnBadge = C((p) => h("span", base(p, "mn-badge mn-tone-" + s(p.tone || "accent")), s(p.text)));
export const MnChip = C((p) => h("span", base(p, "mn-chip"), [h("span", s(p.text)), b(p.removable) ? h("button", { type: "button", class: "mn-chip-x", "aria-label": "Remove " + s(p.text), onClick: () => call(p.on_close, p.text) }, "×") : null]));
export const MnAvatar = C((p) =>
  h(
    "span",
    { ...base(p, "mn-avatar mn-avatar-" + s(p.size || "md")), role: "img", "aria-label": s(p.name) },
    safe(s(p.src))
      ? [h("img", { src: safe(s(p.src)), alt: "" })]
      : s(p.name)
          .split(/\s+/)
          .filter(Boolean)
          .slice(0, 2)
          .map((w) => w[0].toUpperCase())
          .join(""),
  ),
);
export const MnTooltip = C((p) => h("span", { ...base(p, "mn-tooltip"), tabindex: 0, "aria-describedby": s(p.id) + "_tip" }, [h("span", s(p.text)), h("span", { role: "tooltip", id: s(p.id) + "_tip", class: "mn-tip" }, s(p.tip))]));
export const MnAlert = C(
  (p, _sl, st) => {
    if (st.value === "closed") return null;
    const tone = s(p.tone || "info");
    return h("div", { ...base(p, "mn-alert mn-tone-" + tone), role: tone === "warn" || tone === "danger" ? "alert" : "status" }, [
      h("div", [h("strong", s(p.title)), h("p", s(p.text))]),
      b(p.dismissible) ? h("button", { type: "button", class: "mn-alert-x", "aria-label": "Dismiss", onClick: () => ((st.value = "closed"), call(p.on_close)) }, "×") : null,
    ]);
  },
  "__closed",
);
export const MnToastArea = C((p) => h("div", { ...base(p, "mn-toasts mn-toasts-" + s(p.position || "bottom-right")), role: "status", "aria-live": "polite" }));
export const MnEmptyState = C((p) =>
  h("div", base(p, "mn-empty"), [
    h("span", { class: "mn-icon mn-empty-icon", "aria-hidden": "true" }, [icon(s(p.icon))]),
    h("h3", s(p.title)),
    h("p", { class: "mn-muted" }, s(p.text)),
    s(p.action_label) ? h("button", { type: "button", class: "mn-button mn-primary", onClick: () => call(p.on_click) }, s(p.action_label)) : null,
  ]),
);
export const MnMarkdown = C((p) => el("mn-markdown", p, "mn-markdown", {}, { text: s(p.text) }));
export const MnVideoEmbed = C((p) => {
  const src = s(p.src).trim();
  const yt = /(?:youtube\.com\/watch\?v=|youtu\.be\/)([\w-]+)/.exec(src);
  const vm = /vimeo\.com\/(\d+)/.exec(src);
  const embed = yt ? "https://www.youtube-nocookie.com/embed/" + yt[1] : vm ? "https://player.vimeo.com/video/" + vm[1] : "";
  return h("div", base(p, "mn-video"), [embed ? h("iframe", { src: embed, title: s(p.title), loading: "lazy", allowfullscreen: true, referrerpolicy: "strict-origin-when-cross-origin" }) : /^https?:\/\//.test(src) ? h("video", { src, controls: true, preload: "metadata", "aria-label": s(p.title) }) : null]);
});
export const MnMapPlaceholder = C((p) =>
  h("figure", base(p, "mn-map"), [
    h("div", { class: "mn-map-box", "aria-hidden": "true" }),
    h("figcaption", [h("strong", s(p.label)), " ", h("span", { class: "mn-muted" }, n(p.lat) + ", " + n(p.lon)), " · ", h("a", { href: "https://www.openstreetmap.org/?mlat=" + n(p.lat) + "&mlon=" + n(p.lon) + "#map=15/" + n(p.lat) + "/" + n(p.lon), rel: "noopener noreferrer" }, "Open map")]),
  ]),
);
export const MnBarChart = C((p) => el("mn-bar-chart", p, "", { label: s(p.label), unit: s(p.unit) }, { data: s(p.data) }));
export const MnPieChart = C((p) => el("mn-pie-chart", p, "", { label: s(p.label) }, { data: s(p.data) }));
export const MnStatTile = C((p) =>
  h("div", base(p, "mn-stat"), [h("div", { class: "mn-label" }, s(p.label)), h("div", { class: "mn-stat-value" }, s(p.value)), h("div", { class: "mn-stat-delta mn-trend-" + s(p.trend || "flat") }, [h("span", { "aria-hidden": "true" }, s(p.trend) === "up" ? "▲" : s(p.trend) === "down" ? "▼" : "▬"), " " + s(p.delta)])]),
);
export const MnTestimonial = C((p) => h("figure", base(p, "mn-testimonial"), [h("blockquote", s(p.quote)), h("figcaption", [h("strong", s(p.author)), s(p.role) ? " · " + s(p.role) : ""])]));
const barLines = (t: string) =>
  t
    .split("\n")
    .filter((l) => l.trim())
    .map((l) => l.split("|").map((x) => x.trim()));
export const MnFeatureGrid = C((p) =>
  h(
    "div",
    base(p, "mn-grid mn-cols-" + s(p.columns || 3) + " mn-features"),
    barLines(s(p.items)).map((f) => h("div", { class: "mn-feature" }, [h("span", { class: "mn-icon mn-feature-icon", "aria-hidden": "true" }, [icon(f[0] in ICONS ? f[0] : "check")]), h("h3", f[1] ?? ""), h("p", { class: "mn-muted" }, f[2] ?? "")])),
  ),
);
export const MnPricingTable = C((p) =>
  h(
    "div",
    base(p, "mn-pricing"),
    barLines(s(p.plans)).map((pl) =>
      h("div", { class: cx("mn-plan", pl[0] === s(p.highlight) && "mn-plan-hi") }, [
        h("h3", pl[0]),
        h("p", { class: "mn-price" }, pl[1] ?? ""),
        h(
          "ul",
          (pl[2] ?? "")
            .split(";")
            .map((x) => x.trim())
            .filter(Boolean)
            .map((x) => h("li", x)),
        ),
        h("button", { type: "button", class: cx("mn-button", pl[0] === s(p.highlight) ? "mn-primary" : "mn-secondary"), onClick: () => call(p.on_select, pl[0]) }, "Choose " + pl[0]),
      ]),
    ),
  ),
);
export const MnHero = C((p) => {
  const page = s(p.cta_page);
  const cta = s(p.cta_label) ? (page ? h(RouterLink, { class: "mn-button mn-primary mn-hero-cta", to: href(page), onClick: () => call(p.on_click) }, () => s(p.cta_label)) : h("button", { type: "button", class: "mn-button mn-primary mn-hero-cta", onClick: () => call(p.on_click) }, s(p.cta_label))) : null;
  return h("section", base(p, "mn-hero"), [h("div", { class: "mn-hero-text" }, [h("h1", { class: "mn-hero-title" }, s(p.title)), h("p", { class: "mn-hero-sub" }, s(p.subtitle)), cta]), safe(s(p.image)) ? h("img", { class: "mn-hero-img", src: safe(s(p.image)), alt: "" }) : null]);
});

// ---- navigation
const navPages = (v: unknown) => {
  const ids = arr(v);
  return ids.length ? PAGES.filter((pg) => ids.includes(pg.id)) : PAGES.filter((pg) => !pg.hidden && !pg.path.includes(":"));
};
const navA = (id: string, children: () => (VNode | string)[]) => h(RouterLink, { to: href(id), activeClass: "", exactActiveClass: "", ariaCurrentValue: "page" }, children);
const links = (v: unknown) => navPages(v).map((pg) => h("li", [navA(pg.id, () => [pg.title])]));
export const MnNavbar = C(
  (p, _sl, st) =>
    h("nav", { ...base(p, cx("mn-navbar", b(st.value) && "mn-open")), "aria-label": "Main" }, [
      h(RouterLink, { class: "mn-brand", to: href(PAGES[0]?.id ?? "") }, () => s(p.brand)),
      h("button", { type: "button", class: "mn-nav-toggle", "aria-expanded": String(b(st.value)), "aria-controls": s(p.id) + "_links", "aria-label": "Menu", onClick: () => (st.value = !b(st.value)) }, "☰"),
      h("ul", { id: s(p.id) + "_links", class: "mn-navlinks", onClick: () => (st.value = false) }, links(p.pages)),
    ]),
  "__open",
);
export const MnSidebarNav = C((p) => h("nav", { ...base(p, "mn-sidenav"), "aria-label": s(p.title) || "Sections" }, [s(p.title) ? h("h2", { class: "mn-label" }, s(p.title)) : null, h("ul", links(p.pages))]));
export const MnTabBar = C((p) => {
  const icons = arr(p.icons);
  return h("nav", { ...base(p, "mn-tabbar"), "aria-label": "Tabs" }, [h("ul", navPages(p.pages).map((pg, i) => h("li", [navA(pg.id, () => [h("span", { class: "mn-icon", "aria-hidden": "true" }, [icon(icons[i] ?? "home")]), h("span", pg.title)])])))]);
});
export const MnBreadcrumb = C((p) => {
  const trail = arr(p.pages).length ? navPages(p.pages) : PAGES.slice(0, 1);
  const here = PAGES.find((pg) => href(pg.id) === window.location.pathname);
  const all = here && trail[trail.length - 1]?.id !== here.id ? [...trail, here] : trail;
  return h("nav", { ...base(p, "mn-breadcrumb"), "aria-label": "Breadcrumb" }, [h("ol", all.map((pg, i) => (i === all.length - 1 ? h("li", { "aria-current": "page" }, pg.title) : h("li", [h(RouterLink, { to: href(pg.id) }, () => pg.title)]))))]);
});
export const MnLink = C((p) => {
  const page = s(p.page);
  if (page) return h(RouterLink, { ...base(p, "mn-link"), to: href(page) }, () => s(p.text));
  const url = safe(s(p.url));
  return h("a", { ...base(p, "mn-link"), href: url || "#", rel: /^https?:/.test(url) ? "noopener noreferrer" : undefined }, s(p.text));
});
export const MnFooter = C((p) => h("div", base(p, "mn-footer"), [h("p", s(p.text)), arr(p.pages).length ? h("ul", { class: "mn-footer-links" }, links(p.pages)) : null]));
export const MnMenu = C((p) => el("mn-menu", p, "mn-menu", { label: s(p.label), items: arr(p.items).join(",") }, {}, { "mn-select": (v) => call(p.on_select, v) }));
export const MnPagination = C((p, _sl, st) => el("mn-pagination", p, "", { value: String(n(st.value) || 1), pages: s(p.pages) }, {}, { "mn-change": (v) => commit(p, "value", "change", v, st) }));
export const MnStepper = C((p) => h("ol", base(p, "mn-stepper"), arr(p.steps).map((st, i) => h("li", { class: cx("mn-step", i < n(p.value) && "mn-done", i === n(p.value) && "mn-current"), "aria-current": i === n(p.value) ? "step" : undefined }, [h("span", { class: "mn-step-n" }, String(i + 1)), " " + st]))));

// ---- inputs
export const MnButton = C((p) => h("button", { ...base(p, "mn-button mn-" + s(p.variant || "primary")), type: "button", disabled: b(p.disabled), onClick: () => call(p.on_click) }, s(p.label)));
export const MnToggle = C((p, _sl, st) => h("label", base(p, "mn-toggle"), [h("input", { type: "checkbox", role: "switch", checked: b(st.value), onChange: (e: Event) => commit(p, "value", "change", (e.target as HTMLInputElement).checked, st) }), h("span", { class: "mn-switch", "aria-hidden": "true" }), h("span", s(p.label))]));
export const MnCheckbox = C((p, _sl, st) => h("label", base(p, "mn-check"), [h("input", { type: "checkbox", checked: b(st.value), onChange: (e: Event) => commit(p, "value", "change", (e.target as HTMLInputElement).checked, st) }), h("span", s(p.label))]));
export const MnSlider = C((p, _sl, st) =>
  h("div", base(p, "mn-field mn-slider"), [
    h("label", { for: s(p.id) + "_in" }, [h("span", s(p.label)), " ", h("output", String(n(st.value))), " ", h("span", s(p.unit))]),
    h("input", { id: s(p.id) + "_in", type: "range", min: n(p.min), max: n(p.max), step: n(p.step) || 1, value: n(st.value), onInput: (e: Event) => (st.value = Number((e.target as HTMLInputElement).value)), onChange: (e: Event) => commit(p, "value", "change", Number((e.target as HTMLInputElement).value), st) }),
  ]),
);
export const MnNumberInput = C((p, _sl, st) => {
  const put = (x: number) => commit(p, "value", "change", Math.min(n(p.max), Math.max(n(p.min), x)), st);
  const step = n(p.step) || 1;
  return h("div", base(p, "mn-field"), [
    h("label", { for: s(p.id) + "_in" }, s(p.label)),
    h("div", { class: "mn-number" }, [
      h("button", { type: "button", "aria-label": "Decrease", onClick: () => put(n(st.value) - step) }, "−"),
      h("input", { id: s(p.id) + "_in", type: "number", inputmode: "decimal", min: n(p.min), max: n(p.max), step, value: n(st.value), onChange: (e: Event) => put(Number((e.target as HTMLInputElement).value)) }),
      h("button", { type: "button", "aria-label": "Increase", onClick: () => put(n(st.value) + step) }, "+"),
      h("span", { class: "mn-unit" }, s(p.unit)),
    ]),
  ]);
});
const field = (p: P, st: Ref<unknown>, input: VNode) => h("div", base(p, "mn-field"), [h("label", { for: s(p.id) + "_in" }, s(p.label)), input]);
export const MnTextInput = C((p, _sl, st) =>
  field(p, st, h("input", { id: s(p.id) + "_in", type: s(p.kind || "text"), value: s(st.value), placeholder: s(p.placeholder), autocomplete: "off", onChange: (e: Event) => commit(p, "value", "change", (e.target as HTMLInputElement).value, st), onKeydown: (e: KeyboardEvent) => e.key === "Enter" && commit(p, "value", "submit", (e.target as HTMLInputElement).value, st) })),
);
export const MnTextarea = C((p, _sl, st) => field(p, st, h("textarea", { id: s(p.id) + "_in", rows: n(p.rows) || 4, value: s(st.value), placeholder: s(p.placeholder), onChange: (e: Event) => commit(p, "value", "change", (e.target as HTMLTextAreaElement).value, st) })));
export const MnDatePicker = C((p, _sl, st) => field(p, st, h("input", { id: s(p.id) + "_in", type: s(p.kind || "date"), value: s(st.value), onChange: (e: Event) => commit(p, "value", "change", (e.target as HTMLInputElement).value, st) })));
export const MnColorPicker = C((p, _sl, st) => field(p, st, h("input", { id: s(p.id) + "_in", type: "color", value: s(st.value), onChange: (e: Event) => commit(p, "value", "change", (e.target as HTMLInputElement).value, st) })));
export const MnSearchBox = C((p, _sl, st) => h("div", { ...base(p, "mn-search"), role: "search" }, [h("input", { type: "search", value: s(st.value), placeholder: s(p.placeholder), "aria-label": s(p.placeholder) || "Search", onInput: (e: Event) => commit(p, "value", "change", (e.target as HTMLInputElement).value, st), onKeydown: (e: KeyboardEvent) => e.key === "Enter" && call(p.on_submit, st.value) })]));
export const MnSelect = C((p, _sl, st) => field(p, st, h("select", { id: s(p.id) + "_in", value: s(st.value), onChange: (e: Event) => commit(p, "value", "change", (e.target as HTMLSelectElement).value, st) }, arr(p.options).map((o) => h("option", { value: o, selected: o === s(st.value) }, o)))));
export const MnRadio = C((p, _sl, st) => h("fieldset", base(p, "mn-radio"), [h("legend", s(p.label)), ...arr(p.options).map((o) => h("label", [h("input", { type: "radio", name: s(p.id), value: o, checked: s(st.value) === o, onChange: () => commit(p, "value", "change", o, st) }), " ", h("span", o)]))]));
export const MnFileUpload = C((p) =>
  h("div", base(p, "mn-field"), [
    h("label", { for: s(p.id) + "_in" }, s(p.label)),
    h("input", {
      id: s(p.id) + "_in",
      type: "file",
      accept: s(p.accept),
      onChange: (e: Event) => {
        const f = (e.target as HTMLInputElement).files?.[0];
        if (f)
          void f
            .slice(0, 262144)
            .text()
            .then((t) => (call(p.set_value, t), call(p.on_change, f.name)));
      },
    }),
  ]),
);
export const MnJoystick = C((p) =>
  el("mn-joystick", p, "", { mode: s(p.mode || "stick"), label: s(p.label) }, {}, {
    "mn-change": (v) => {
      const xy = v as { x: number; y: number };
      call(p.set_x, xy.x);
      call(p.set_y, xy.y);
      call(p.on_change, xy.x + "," + xy.y);
    },
    "mn-release": () => (call(p.set_x, 0), call(p.set_y, 0), call(p.on_release, "0,0")),
  }),
);
export const MnCalendarMonth = C((p, _sl, st) => el("mn-calendar", p, "", { month: s(p.month), value: s(st.value) }, {}, { "mn-change": (v) => commit(p, "value", "change", v, st) }));

// ---- data (custom elements reading the collections through window.MN_HOST)
function useGo() {
  const router = useRouter();
  return (page: string, params: Record<string, unknown>) => void router.push(href(page, params));
}
const dataAttrs = (p: P, keys: string[]): Record<string, string> => Object.fromEntries(keys.map((k) => [k.replace(/_/g, "-"), arr(p[k]).length > 1 ? arr(p[k]).join(",") : s(p[k])]));
const rowsOf = (p: P) => (Array.isArray(p.rows) && p.rows.length ? p.rows : undefined);
function dataComp(tag: string, keys: string[], extra?: (p: P) => Record<string, unknown>) {
  return defineComponent({
    inheritAttrs: false,
    setup(_: unknown, { attrs }: { attrs: Record<string, unknown> }) {
      const go = useGo();
      return () => {
        const p = attrs as P;
        return el(tag, p, "", dataAttrs(p, keys), { rows: rowsOf(p), ...(extra ? extra(p) : {}) }, {
          "mn-select": (r) => {
            call(p.on_select, r);
            if (s(p.link_to)) go(s(p.link_to), { id: (r as { id?: unknown }).id });
          },
        });
      };
    },
  });
}
export const MnList = dataComp("mn-list", ["collection", "title_field", "subtitle_field"], (p) => ({ rows: rowsOf(p) ?? (p.collection ? undefined : s(p.items).split("\n").filter((l) => l.trim()).map((l, i) => ({ id: i + 1, title: l.trim() }))) }));
export const MnCardGrid = dataComp("mn-card-grid", ["collection", "title_field", "text_field", "image_field", "columns"]);
export const MnDataTable = dataComp("mn-data-table", ["collection", "page_size", "columns", "searchable"]);
export const MnKanbanColumn = dataComp("mn-kanban", ["collection", "field", "equals", "title_field", "title"]);
export const MnListItem = C((p) => {
  const body = [h("span", { class: "mn-icon", "aria-hidden": "true" }, [icon(s(p.icon))]), h("span", { class: "mn-li-text" }, [h("span", { class: "mn-li-title" }, s(p.title)), s(p.subtitle) ? h("span", { class: "mn-li-sub" }, s(p.subtitle)) : null])];
  return s(p.link_to) ? h(RouterLink, { ...base(p, "mn-list-item mn-clickable"), to: href(s(p.link_to)), onClick: () => call(p.on_click) }, () => body) : h("div", { ...base(p, "mn-list-item"), onClick: () => call(p.on_click) }, body);
});
export const MnCollectionForm = defineComponent({
  inheritAttrs: false,
  setup(_: unknown, { attrs }: { attrs: Record<string, unknown> }) {
    const go = useGo();
    return () => {
      const p = attrs as P;
      return el("mn-record-form", p, "", { collection: s(p.collection), fields: arr(p.fields).join(","), mode: s(p.mode || "create"), "submit-label": s(p.submit_label) }, { value: p.value }, {
        "mn-submit": (r) => {
          call(p.set_value, r);
          call(p.on_submit, r);
          if (s(p.then)) go(s(p.then), { id: (r as { id?: unknown } | null)?.id });
        },
      });
    };
  },
});
export const MnRecordDetail = C((p) => el("mn-record-detail", p, "", { collection: s(p.collection), fields: arr(p.fields).join(",") }, { record: p.record }));
export const MnLoginForm = C((p) => el("mn-login-form", p, "", { title: s(p.title), "submit-label": s(p.submit_label), signup: String(b(p.signup)) }, {}, { "mn-submit": (v) => call(p.on_submit, v) }));
