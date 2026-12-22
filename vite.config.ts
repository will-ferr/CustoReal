// `defineConfig` from "vitest/config" rather than plain "vite" — it's the
// same function, re-exported with the `test` option's types merged in, so
// this one file can configure both `vite dev`/`vite build` and `vitest`.
import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// Tauri-specific tweaks, per Tauri's own Vite integration guide: a fixed
// dev server port (tauri.conf.json's devUrl points at it), and ignoring
// src-tauri/ so a `cargo build` while `vite dev` is running doesn't trigger
// an unrelated frontend reload.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  test: {
    // No component/DOM tests yet — just the pure decimal/permission logic
    // in src/lib and src/types.ts, which needs no browser environment at
    // all. Switch to "jsdom" (and add @testing-library/react) the day a
    // component itself gets a test.
    environment: "node",
  },
});
