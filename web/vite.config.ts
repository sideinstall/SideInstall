import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  define: {
    // Where the site is published, for a dev server's links to files only a
    // published copy has (src/lib/site.ts); a published copy uses its own address.
    __PUBLISHED_SITE__: JSON.stringify(process.env.SIW_PUBLISHED_SITE ?? "https://sideinstall.github.io/"),
  },
  worker: { format: "es" },
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
  },
  build: { target: "safari16" },
});
