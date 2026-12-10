// Minimal stand-in types for checking generated code with tsc when the real
// packages are not installed (no network installs here). They check our code's
// own consistency (names, calls, types), not the libraries' real APIs.
declare module "react" {
  export type ReactNode = any;
  export type CSSProperties = Record<string, string | number>;
  export function useState<T>(v: T | (() => T)): [T, (v: T | ((p: T) => T)) => void];
  export function useEffect(f: () => void | (() => void), deps?: unknown[]): void;
  export function useRef<T>(v: T): { current: T };
  export function useSyncExternalStore<T>(subscribe: (cb: () => void) => () => void, get: () => T): T;
  export function createElement(tag: any, props?: any, ...children: any[]): any;
  export const StrictMode: any;
}
declare module "react/jsx-runtime" {
  export const jsx: any;
  export const jsxs: any;
  export const Fragment: any;
  export namespace JSX {
    type Element = any;
    interface IntrinsicElements {
      [k: string]: any;
    }
    interface ElementChildrenAttribute {
      children: {};
    }
  }
}
declare module "react-dom/client" {
  export function createRoot(el: Element): { render(n: any): void };
}
declare module "react-router-dom" {
  export const BrowserRouter: any;
  export const Routes: any;
  export const Route: any;
  export const Link: any;
  export function useNavigate(): (to: string) => void;
  export function useLocation(): { pathname: string };
  export function useParams(): Record<string, string | undefined>;
  export function matchPath(pattern: string, path: string): unknown;
}
declare module "vue" {
  export interface Ref<T> {
    value: T;
  }
  export type VNode = any;
  export type DefineComponent<A, B, C> = any;
  export function defineComponent(o: any): any;
  export function h(...a: any[]): any;
  export function ref<T>(v: T): Ref<T>;
  export function watch(src: any, cb: any): void;
  export function reactive<T>(v: T): T;
  export function computed<T>(f: () => T): { readonly value: T };
  export function onMounted(f: () => void): void;
  export function onUnmounted(f: () => void): void;
  export function createApp(c: any): any;
}
declare module "vue-router" {
  export const RouterLink: any;
  export const RouterView: any;
  export function useRouter(): { push(to: string): Promise<unknown> };
  export function useRoute(): { params: Record<string, string | string[]>; meta: Record<string, unknown> };
  export function createRouter(o: any): any;
  export function createWebHistory(): any;
}
declare module "*.vue" {
  const c: any;
  export default c;
}
declare module "@tauri-apps/api/core" {
  export function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
}
declare module "vite" {
  export function defineConfig(c: any): any;
}
declare module "@vitejs/plugin-react" {
  const p: any;
  export default p;
}
declare module "@vitejs/plugin-vue" {
  const p: any;
  export default p;
}
declare module "*.css";
interface ImportMeta {
  readonly env: Record<string, string | undefined>;
}
