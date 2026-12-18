/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** Base URL of the engine API, e.g. `http://127.0.0.1:7878`. Empty = same origin (dev proxy). */
  readonly VITE_API_URL?: string
  /** `1` to run the UI against the in-browser mock engine. */
  readonly VITE_MOCK?: string
}

interface ImportMeta {
  readonly env: ImportMetaEnv
}
