import { defineConfig } from "vite";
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
});
