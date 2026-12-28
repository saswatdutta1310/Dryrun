import { createButton } from "./components.js";
import { createIcon } from "./icons.js";
import { INITIAL_HISTORY, INITIAL_TRANSACTION, PROGRESS_STEPS } from "./data.js";
import { renderHistoryScreen } from "./screens/history.js";
import { renderProgressScreen } from "./screens/progress.js";
import { renderResultScreen } from "./screens/result.js";
import { renderReviewScreen } from "./screens/review.js";
import {
  renderEmptyState,
  renderErrorState,
  renderLoadingState,
} from "./screens/states.js";
import { renderTaskScreen } from "./screens/task.js";
import { getTheme, initTheme, toggleTheme } from "./theme.js";

const appState = {
  screen: "review",
  viewMode: "live", // "live" | "loading" | "empty" | "error"
  historyQuery: "",
  tx: structuredClone(INITIAL_TRANSACTION),
  activeFileId: INITIAL_TRANSACTION.files[2].id,
  progressCompleted: PROGRESS_STEPS.length,
  result: {
    txId: "tx-1",
    workspace: INITIAL_TRANSACTION.workspace,
    outcome: "committed",
    committed: INITIAL_TRANSACTION.files.filter((f) => f.selected),
    skipped: INITIAL_TRANSACTION.files.filter((f) => !f.selected),
  },
  history: structuredClone(INITIAL_HISTORY),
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
      { id: "review", label: "Review" },
      { id: "result", label: "Result" },
      { id: "history", label: "History" },
    ];
    for (const tab of tabs) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "app-tab";
      btn.textContent = tab.label;
      if (appState.viewMode === "live" && appState.screen === tab.id) {
        btn.setAttribute("aria-current", "page");
      }
      btn.addEventListener("click", () => {
        clearTimer();
        appState.viewMode = "live";
        appState.screen = tab.id;
        renderApp();
      });
      nav.appendChild(btn);
    }

    for (const stateTab of [
      { id: "loading", label: "Loading State" },
      { id: "empty", label: "Empty State" },
      { id: "error", label: "Error State" },
    ]) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "app-tab";
      btn.textContent = stateTab.label;
      if (appState.viewMode === stateTab.id) {
        btn.setAttribute("aria-current", "page");
      }
      btn.addEventListener("click", () => {
        clearTimer();
        appState.viewMode = stateTab.id;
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

  if (appState.viewMode === "loading") {
    main.appendChild(
      renderLoadingState({
        title: "Loading workspace diff…",
        description:
          "Comparing shadow files, spreadsheet formulas, and PDF page counts.",
      })
    );
    return;
  }

  if (appState.viewMode === "empty") {
    main.appendChild(
      renderEmptyState({
        title: "No staged changes in this workspace",
        description:
          "Your real folder and shadow workspace are identical. Start a task to stage edits safely.",
        actionLabel: "Start New Task",
        onAction: () => {
          appState.viewMode = "live";
          appState.screen = "task";
          renderApp();
        },
      })
    );
    return;
  }

  if (appState.viewMode === "error") {
    main.appendChild(
      renderErrorState({
        what: "Commit blocked: 'notes.txt' was edited outside the transaction while tx-1 was open.",
        next: "Run 'dryrun resolve notes.txt --keep-mine|--keep-agent|--keep-both' or inspect the diff before retrying.",
        onRetry: () => {
          appState.viewMode = "live";
          appState.screen = "review";
          renderApp();
        },
        onReset: () => {
          appState.viewMode = "live";
          appState.screen = "review";
          renderApp();
        },
      })
    );
    return;
  }

  if (appState.screen === "task") {
    main.appendChild(
      renderTaskScreen({
        workspace: appState.tx.workspace,
        task: appState.tx.task,
        onStart: startSimulatedProgress,
      })
    );
  } else if (appState.screen === "progress") {
    main.appendChild(
      renderProgressScreen({
        txId: appState.tx.id,
        task: appState.tx.task,
        steps: PROGRESS_STEPS,
        completedSteps: appState.progressCompleted,
        onOpenReview: () => {
          appState.screen = "review";
          renderApp();
        },
        onCancel: () => {
          clearTimer();
          appState.result = {
            txId: appState.tx.id,
            workspace: appState.tx.workspace,
            outcome: "rolled_back",
            committed: [],
            skipped: appState.tx.files,
          };
          appState.screen = "result";
          renderApp();
        },
      })
    );
  } else if (appState.screen === "review") {
    main.appendChild(
      renderReviewScreen({
        tx: appState.tx,
        activeFileId: appState.activeFileId,
        onSelectFile: (fileId) => {
          appState.activeFileId = fileId;
          renderApp();
        },
        onToggleApprove: (fileId, checked) => {
          const target = appState.tx.files.find((f) => f.id === fileId);
          if (target) target.selected = checked;
          renderApp();
        },
        onSetAllApproved: (approveAll) => {
          for (const f of appState.tx.files) f.selected = approveAll;
          renderApp();
        },
        onCommitSelected: () => {
          const committed = appState.tx.files.filter((f) => f.selected);
          const skipped = appState.tx.files.filter((f) => !f.selected);
          appState.result = {
            txId: appState.tx.id,
            workspace: appState.tx.workspace,
            outcome: "committed",
            committed,
            skipped,
          };
          appState.screen = "result";
          renderApp();
        },
        onRollback: () => {
          appState.result = {
            txId: appState.tx.id,
            workspace: appState.tx.workspace,
            outcome: "rolled_back",
            committed: [],
            skipped: appState.tx.files,
          };
          appState.screen = "result";
          renderApp();
        },
      })
    );
  } else if (appState.screen === "result") {
    main.appendChild(
      renderResultScreen({
        result: appState.result,
        onUndo: () => {
          appState.screen = "review";
          renderApp();
        },
        onNewTask: () => {
          appState.screen = "task";
          renderApp();
        },
        onViewHistory: () => {
          appState.screen = "history";
          renderApp();
        },
      })
    );
  } else {
    main.appendChild(
      renderHistoryScreen({
        records: appState.history,
        query: appState.historyQuery,
        onQueryChange: (q) => {
          appState.historyQuery = q;
          renderApp();
        },
        onInspect: () => {
          appState.screen = "review";
          renderApp();
        },
        onUndo: (txId) => {
          appState.history.unshift({
            id: `tx-undo-${appState.history.length}`,
            state: "PREVIEW",
            workspace: appState.tx.workspace,
            summary: `Inverse undo transaction for ${txId}`,
            timestamp: "Just now",
            canUndo: false,
          });
          appState.screen = "review";
          renderApp();
        },
        onNewTask: () => {
          appState.screen = "task";
          renderApp();
        },
      })
    );
  }
}

initTheme();
renderApp();
