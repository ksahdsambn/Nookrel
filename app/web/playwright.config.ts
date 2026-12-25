import { defineConfig } from "@playwright/test";
import os from "node:os";

// Distinguish an explicitly user-provided external server URL from managed per-test isolated servers.
if (process.env.NOOKREL_E2E_EXTERNAL === undefined) {
  process.env.NOOKREL_E2E_EXTERNAL = process.env.NOOKREL_E2E_BASE_URL?.trim() ? "1" : "0";
}
const isExternal = process.env.NOOKREL_E2E_EXTERNAL === "1";
const configuredBaseUrl = isExternal
  ? process.env.NOOKREL_E2E_BASE_URL!.trim()
  : "http://127.0.0.1:18080";
process.env.NOOKREL_E2E_INIT_TOKEN ||= "e2e-owner-init-token-2026";

const defaultWorkers = isExternal
  ? 1
  : Math.min(8, Math.max(1, Math.floor(os.cpus().length / 2)));
const resolvedWorkers = Number(process.env.NOOKREL_E2E_WORKERS) || defaultWorkers;

const multiEngine = process.env.NOOKREL_E2E_MULTI_ENGINE === "1";
const requestedBrowser = process.env.NOOKREL_E2E_BROWSER as
  | "chromium"
  | "firefox"
  | "webkit"
  | undefined;

export default defineConfig({
  testDir: "./e2e",
  timeout: 90_000,
  workers: resolvedWorkers,
  retries: 0,
  reporter: "list",
  use: {
    baseURL: configuredBaseUrl,
    headless: true,
    reducedMotion: "reduce",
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
});
