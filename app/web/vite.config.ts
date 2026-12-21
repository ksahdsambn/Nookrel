import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  build: {
    target: "es2023",
    sourcemap: false,
    modulePreload: false,
    outDir: "dist",
    emptyOutDir: true,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes("/src/i18n/locales/zh-CN.json")) return "locale-zh-CN";
          if (id.includes("/src/i18n/locales/en.json")) return "locale-en";
          return undefined;
        },
      },
    },
  },
});
