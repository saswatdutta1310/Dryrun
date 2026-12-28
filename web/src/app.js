import { createButton } from "./components.js";
import { createIcon } from "./icons.js";
import { INITIAL_TRANSACTION, PROGRESS_STEPS } from "./data.js";
import { renderProgressScreen } from "./screens/progress.js";
import { renderTaskScreen } from "./screens/task.js";
import { getTheme, initTheme, toggleTheme } from "./theme.js";

const appState = {
  screen: "task",
  tx: structuredClone(INITIAL_TRANSACTION),
  progressCompleted: PROGRESS_STEPS.length,
};

let progressTimer = null;

function clearTimer() {
  if (progressTimer !== null) {
    window.clearInterval(progressTimer);
    progressTimer = null;
  }
}

function renderHeader() {
  const markSlot = document.getElementById("app-brand-mark");
  if (markSlot && markSlot.childElementCount === 0) {
    markSlot.appendChild(createIcon("mark", 18));
  }

  const nav = document.getElementById("app-nav");
  if (nav) {
    nav.replaceChildren();
    const tabs = [
      { id: "task", label: "New Task" },
      { id: "progress", label: "Progress" },
    ];
    for (const tab of tabs) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "app-tab";
      btn.textContent = tab.label;
      if (appState.screen === tab.id) {
        btn.setAttribute("aria-current", "page");
      }
      btn.addEventListener("click", () => {
        clearTimer();
        appState.screen = tab.id;
        renderApp();
      });
      nav.appendChild(btn);
    }
  }

  const themeSlot = document.getElementById("app-theme-slot");
  if (themeSlot) {
    themeSlot.replaceChildren();
    const current = getTheme();
    themeSlot.appendChild(
      createButton({
        label: current === "dark" ? "Dark" : "Light",
        variant: "secondary",
        size: "sm",
        icon: current === "dark" ? "moon" : "sun",
        onClick: () => {
          toggleTheme();
          renderHeader();
        },
      })
    );
  }
}

function startSimulatedProgress({ workspace, task }) {
  clearTimer();
  appState.tx.workspace = workspace;
  appState.tx.task = task;
  appState.progressCompleted = 0;
  appState.screen = "progress";
  renderApp();

  progressTimer = window.setInterval(() => {
    appState.progressCompleted += 1;
    if (appState.progressCompleted >= PROGRESS_STEPS.length) {
      clearTimer();
    }
    renderApp();
  }, 350);
}

function renderApp() {
  renderHeader();
  const main = document.getElementById("app-main");
  if (!main) return;
  main.replaceChildren();

  if (appState.screen === "task") {
    main.appendChild(
      renderTaskScreen({
        workspace: appState.tx.workspace,
        task: appState.tx.task,
        onStart: startSimulatedProgress,
      })
    );
  } else {
    main.appendChild(
      renderProgressScreen({
        txId: appState.tx.id,
        task: appState.tx.task,
        steps: PROGRESS_STEPS,
        completedSteps: appState.progressCompleted,
        onOpenReview: () => {
          appState.screen = "task";
          renderApp();
        },
        onCancel: () => {
          clearTimer();
          appState.screen = "task";
          renderApp();
        },
      })
    );
  }
}

initTheme();
renderApp();
