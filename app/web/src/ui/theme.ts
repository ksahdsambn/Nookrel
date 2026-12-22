export type ThemeMode = "dark" | "light";

const STORAGE_KEY = "nookrel.theme";
const listeners = new Set<(mode: ThemeMode) => void>();
let storageBound = false;

function normalizeTheme(value: string | null | undefined): ThemeMode {
  return value === "light" || value === "dark" ? value : "dark";
}

function readStoredTheme(): ThemeMode {
  try {
    return normalizeTheme(window.localStorage.getItem(STORAGE_KEY));
  } catch {
    return "dark";
  }
}

function applyThemeToDom(mode: ThemeMode): void {
  if (typeof document === "undefined") {
    return;
  }
  document.documentElement.dataset.theme = mode;
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute("content", mode === "light" ? "#eef2f9" : "#070b14");
  }
}

function notify(mode: ThemeMode): void {
  for (const cb of listeners) {
    try {
      cb(mode);
    } catch {
      // Isolate subscriber errors so all listeners stay updated.
    }
  }
}

function ensureStorageListener(): void {
  if (storageBound || typeof window === "undefined") {
    return;
  }
  storageBound = true;
  window.addEventListener("storage", (event) => {
    if (event.key !== STORAGE_KEY) {
      return;
    }
    const next = normalizeTheme(event.newValue);
    applyThemeToDom(next);
    notify(next);
  });
}

export function getTheme(): ThemeMode {
  if (typeof document !== "undefined") {
    const attr = document.documentElement.dataset.theme;
    if (attr === "dark" || attr === "light") {
      return attr;
    }
  }
  if (typeof window !== "undefined") {
    return readStoredTheme();
  }
  return "dark";
}

export function setTheme(mode: ThemeMode): void {
  const next = normalizeTheme(mode);
  applyThemeToDom(next);
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(STORAGE_KEY, next);
    } catch {
      // Ignore storage quota or privacy-mode errors.
    }
  }
  notify(next);
}

export function toggleTheme(): ThemeMode {
  const next: ThemeMode = getTheme() === "dark" ? "light" : "dark";
  setTheme(next);
  return next;
}

export function subscribeTheme(cb: (mode: ThemeMode) => void): () => void {
  ensureStorageListener();
  listeners.add(cb);
  return () => {
    listeners.delete(cb);
  };
}
