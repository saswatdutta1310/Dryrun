import { initDemo } from "./demo.js";

const INSTALL_COMMANDS = {
  unix: "curl -fsSL https://raw.githubusercontent.com/saswatdutta1310/Dryrun/main/install.sh | sh",
  windows: "irm https://raw.githubusercontent.com/saswatdutta1310/Dryrun/main/install.ps1 | iex",
};

function initTheme() {
  const root = document.documentElement;
  const saved = window.localStorage.getItem("dryrun-site-theme");
  const initial =
    saved ||
    (window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light");
  root.setAttribute("data-theme", initial);

  const btn = document.getElementById("theme-toggle");
  const label = document.getElementById("theme-label");
  if (!btn || !label) return;

  const sync = (theme) => {
    label.textContent = theme === "dark" ? "Dark" : "Light";
    btn.setAttribute("aria-pressed", String(theme === "dark"));
  };
  sync(initial);

  btn.addEventListener("click", () => {
    const next = root.getAttribute("data-theme") === "dark" ? "light" : "dark";
    root.setAttribute("data-theme", next);
    window.localStorage.setItem("dryrun-site-theme", next);
    sync(next);
  });
}

function initInstallBox() {
  const tabs = Array.from(document.querySelectorAll("[data-install-tab]"));
  const codeEl = document.getElementById("install-command");
  const copyBtn = document.getElementById("install-copy");
  const copyLabel = document.getElementById("install-copy-label");
  if (!codeEl || !copyBtn || !copyLabel || tabs.length === 0) return;

  let activeOs = "unix";
  if (/Windows/i.test(navigator.userAgent)) {
    activeOs = "windows";
  }

  const renderOs = (os) => {
    activeOs = os;
    codeEl.textContent = INSTALL_COMMANDS[os] || INSTALL_COMMANDS.unix;
    for (const tab of tabs) {
      const selected = tab.getAttribute("data-install-tab") === os;
      tab.setAttribute("aria-selected", String(selected));
    }
  };

  renderOs(activeOs);

  for (const tab of tabs) {
    tab.addEventListener("click", () => {
      const os = tab.getAttribute("data-install-tab");
      if (os) renderOs(os);
    });
  }

  let resetTimer = null;
  copyBtn.addEventListener("click", async () => {
    const cmd = INSTALL_COMMANDS[activeOs] || INSTALL_COMMANDS.unix;
    try {
      await navigator.clipboard.writeText(cmd);
      copyBtn.setAttribute("data-copied", "true");
      copyLabel.textContent = "Copied";
    } catch {
      copyLabel.textContent = "Select & Copy";
    }
    if (resetTimer !== null) window.clearTimeout(resetTimer);
    resetTimer = window.setTimeout(() => {
      copyBtn.removeAttribute("data-copied");
      copyLabel.textContent = "Copy";
    }, 1800);
  });
}

initTheme();
initInstallBox();
initDemo();
