const STORAGE_KEY = "dryrun-theme";

/**
 * Returns the active theme ("light" or "dark").
 * Falls back to OS preference when no explicit attribute is set.
 * @returns {"light" | "dark"}
 */
export function getTheme() {
  const attr = document.documentElement.getAttribute("data-theme");
  if (attr === "light" || attr === "dark") {
    return attr;
  }
  return window.matchMedia("(prefers-color-scheme: dark)").matches
    ? "dark"
    : "light";
}

/**
 * Applies and persists the selected theme.
 * @param {"light" | "dark"} theme
 */
export function setTheme(theme) {
  const normalized = theme === "dark" ? "dark" : "light";
  document.documentElement.setAttribute("data-theme", normalized);
  try {
    localStorage.setItem(STORAGE_KEY, normalized);
  } catch {
    // Ignore storage errors in restricted browsing contexts.
  }
  return normalized;
}

/**
 * Toggles between light and dark themes.
 * @returns {"light" | "dark"}
 */
export function toggleTheme() {
  return setTheme(getTheme() === "dark" ? "light" : "dark");
}

/**
 * Initializes the document theme from storage or system preference.
 * @returns {"light" | "dark"}
 */
export function initTheme() {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved === "light" || saved === "dark") {
      return setTheme(saved);
    }
  } catch {
    // Ignore storage errors in restricted browsing contexts.
  }
  return getTheme();
}
