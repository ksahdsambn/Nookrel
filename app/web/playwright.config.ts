import { defineConfig } from "@playwright/test";

const externalUrl = process.env.NOOKREL_E2E_BASE_URL;
const multiEngine = process.env.NOOKREL_E2E_MULTI_ENGINE === "1";
const requestedBrowser = process.env.NOOKREL_E2E_BROWSER as
  | "chromium"
  | "firefox"
  | "webkit"
  | undefined;

export default defineConfig({
  testDir: "./e2e",
  timeout: 45_000,
  retries: 0,
  reporter: "list",
  use: {
    baseURL: externalUrl || "http://127.0.0.1:4173",
    headless: true,
  },
  ...(multiEngine
    ? {
        projects: [
          { name: "chromium", use: { browserName: "chromium" } },
          { name: "firefox", use: { browserName: "firefox" } },
          { name: "webkit", use: { browserName: "webkit" } },
        ],
      }
    : requestedBrowser
      ? {
          projects: [{ name: requestedBrowser, use: { browserName: requestedBrowser } }],
        }
      : {}),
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
