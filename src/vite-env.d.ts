/// <reference types="svelte" />
/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** True in the browser build (`vite build --mode web`). */
  readonly MN_WEB: boolean;
}

declare const __APP_VERSION__: string;
