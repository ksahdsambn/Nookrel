import { defineConfig } from "@playwright/test";

const externalUrl = process.env.NOOKREL_E2E_BASE_URL;

export default defineConfig({
  testDir: "./e2e",
  timeout: 45_000,
  retries: 0,
  reporter: "list",
  use: {
    baseURL: externalUrl || "http://127.0.0.1:4173",
    headless: true,
  },
  ...(externalUrl
    ? {}
    : {
        webServer: {
          command: "npx vite preview --host 127.0.0.1 --port 4173 --strictPort",
          url: "http://127.0.0.1:4173",
          reuseExistingServer: false,
          timeout: 15_000,
        },
      }),
});
