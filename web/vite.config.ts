import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  worker: { format: "es" },
  // tailscale-web finds its WASM with new URL("main.wasm", import.meta.url);
  // pre-bundling would move the module away from the file.
  optimizeDeps: { exclude: ["tailscale-web"] },
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
  },
  build: { target: "safari16" },
});
