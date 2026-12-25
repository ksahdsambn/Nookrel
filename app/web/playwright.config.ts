import { defineConfig } from "@playwright/test";

const externalUrl = process.env.NOOKREL_E2E_BASE_URL;
const resolvedBaseUrl = externalUrl || "http://127.0.0.1:18080";
process.env.NOOKREL_E2E_BASE_URL = resolvedBaseUrl;
process.env.NOOKREL_E2E_INIT_TOKEN ||= "e2e-owner-init-token-2026";

const multiEngine = process.env.NOOKREL_E2E_MULTI_ENGINE === "1";
const requestedBrowser = process.env.NOOKREL_E2E_BROWSER as
  | "chromium"
  | "firefox"
  | "webkit"
  | undefined;

export default defineConfig({
  testDir: "./e2e",
  timeout: 60_000,
  workers: 1,
  retries: 0,
  reporter: "list",
  use: {
    baseURL: resolvedBaseUrl,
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
          command: "node ./e2e/start-e2e-server.mjs",
          url: "http://127.0.0.1:18080/health/ready",
          reuseExistingServer: false,
          timeout: 180_000,
        },
      }),
});
