import { createButton } from "./components.js";
import { createIcon } from "./icons.js";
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
  agentEnabled: false,
  viewMode: "loading", // "live" | "loading" | "empty" | "error"
  workspace: "",
  taskPrompt: "",
  historyQuery: "",
  tx: null,
  activeFileId: null,
  progressSteps: [],
  progressCompleted: 0,
  activeTxId: null,
  result: null,
  history: [],
  errorWhat: "",
  errorNext: "",
};

let pollTimer = null;

function clearTimer() {
  if (pollTimer !== null) {
    window.clearInterval(pollTimer);
    pollTimer = null;
  }
}

async function apiJson(path, options = {}) {
  const resp = await fetch(path, {
    credentials: "same-origin",
    headers: {
      "Content-Type": "application/json",
      ...(options.headers || {}),
    },
    ...options,
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) {
    throw new Error(data.error || `Request failed (${resp.status})`);
  }
  return data;
}

function applyServerState(data) {
  appState.agentEnabled = Boolean(data.agentEnabled);
  appState.workspace = data.workspace || "";
  appState.history = data.history || [];

  if (data.transaction) {
    appState.tx = data.transaction;
    if (
      !appState.activeFileId ||
      !appState.tx.files.some((f) => f.id === appState.activeFileId)
    ) {
      appState.activeFileId = appState.tx.files[0]?.id || null;
    }
  } else {
    appState.tx = null;
    appState.activeFileId = null;
  }

  const active = data.activeTask;
  if (appState.agentEnabled && active && active.status === "running") {
    appState.taskPrompt = active.task || "";
    appState.progressSteps = active.steps || [];
    appState.progressCompleted = active.completedSteps || 0;
    appState.activeTxId = active.txId || null;
    appState.viewMode = "live";
    appState.screen = "progress";
    return;
  }

  if (appState.agentEnabled && active && active.status === "error") {
    clearTimer();
    appState.errorWhat = active.error || "Task failed.";
    appState.errorNext = "Check your task or LLM configuration and try again.";
    appState.viewMode = "error";
    return;
  }

  if (appState.tx) {
    clearTimer();
    appState.viewMode = "live";
    appState.screen = "review";
  } else {
    clearTimer();
    appState.viewMode = "live";
    if (!appState.agentEnabled && (appState.screen === "task" || appState.screen === "progress")) {
      appState.screen = "review";
    } else if (appState.agentEnabled && (appState.screen === "progress" || appState.screen === "review")) {
      appState.screen = "task";
    }
  }
}

async function refreshState() {
  try {
    const data = await apiJson("/api/state");
    applyServerState(data);
  } catch (err) {
    clearTimer();
    appState.errorWhat = err.message || "Failed to load workspace state.";
    appState.errorNext = "Ensure the local dryrun web server is still running.";
    appState.viewMode = "error";
  }
  renderApp();
}

function startPolling() {
  clearTimer();
  pollTimer = window.setInterval(async () => {
    try {
      const data = await apiJson("/api/state");
      applyServerState(data);
      renderApp();
    } catch {
      // Keep polling transiently; manual retry handles hard failures.
    }
  }, 400);
}

function renderHeader() {
  const markSlot = document.getElementById("app-brand-mark");
  if (markSlot && markSlot.childElementCount === 0) {
    markSlot.appendChild(createIcon("mark", 18));
  }

  const nav = document.getElementById("app-nav");
  if (nav) {
    nav.replaceChildren();
    const tabs = appState.agentEnabled
      ? [
          { id: "task", label: "New Task" },
          { id: "progress", label: "Progress" },
          { id: "review", label: "Review" },
          { id: "result", label: "Result" },
          { id: "history", label: "History" },
        ]
      : [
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
        appState.viewMode = "live";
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

async function handleStartTask({ task }) {
  appState.taskPrompt = task;
  appState.viewMode = "live";
  appState.screen = "progress";
  appState.progressCompleted = 0;
  renderApp();

  try {
    await apiJson("/api/task", {
      method: "POST",
      body: JSON.stringify({ task }),
    });
    startPolling();
  } catch (err) {
    appState.errorWhat = err.message || "Failed to start task.";
    appState.errorNext = "Set OPENAI_API_KEY or DRYRUN_BASE_URL and retry.";
    appState.viewMode = "error";
    renderApp();
  }
}

function renderApp() {
  renderHeader();
  const main = document.getElementById("app-main");
  if (!main) return;
  main.replaceChildren();

  if (appState.viewMode === "loading") {
    main.appendChild(
      renderLoadingState({
        title: "Loading workspace state…",
        description:
          "Connecting to the local shadow engine and inspecting workspace history.",
      })
    );
    return;
  }

  if (appState.viewMode === "empty") {
    main.appendChild(
      renderEmptyState(
        appState.agentEnabled
          ? {
              title: "No staged changes in this workspace",
              description:
                "Your real folder and shadow workspace are identical. Start a task to stage edits safely.",
              actionLabel: "Start New Task",
              onAction: () => {
                appState.viewMode = "live";
                appState.screen = "task";
                renderApp();
              },
            }
          : {
              title: "No staged changes in this workspace",
              description:
                "Connect your own agent via dryrun-mcp (or run dryrun begin/write), then refresh to review. Only edits made through Dryrun tools are protected.",
              actionLabel: "Refresh",
              onAction: () => {
                refreshState();
              },
            }
      )
    );
    return;
  }

  if (appState.viewMode === "error") {
    main.appendChild(
      renderErrorState({
        what: appState.errorWhat || "An unexpected error occurred.",
        next: appState.errorNext || "Retry or return to the review screen.",
        onRetry: () => {
          refreshState();
        },
        onReset: () => {
          appState.viewMode = "live";
          appState.screen = appState.agentEnabled ? "task" : "review";
          renderApp();
        },
      })
    );
    return;
  }

  if (appState.agentEnabled && appState.screen === "task") {
    main.appendChild(
      renderTaskScreen({
        workspace: appState.workspace,
        task: appState.taskPrompt,
        onStart: handleStartTask,
      })
    );
  } else if (appState.agentEnabled && appState.screen === "progress") {
    main.appendChild(
      renderProgressScreen({
        txId: appState.activeTxId || "pending",
        task: appState.taskPrompt,
        steps: appState.progressSteps,
        completedSteps: appState.progressCompleted,
        onOpenReview: () => {
          refreshState();
        },
        onCancel: async () => {
          clearTimer();
          await apiJson("/api/task/cancel", { method: "POST" }).catch(() => {});
          await refreshState();
        },
      })
    );
  } else if (appState.screen === "review") {
    if (!appState.tx) {
      main.appendChild(
        renderEmptyState(
          appState.agentEnabled
            ? {
                title: "No active transaction to review",
                description: "Run a task first to stage changes in the shadow workspace.",
                actionLabel: "Start New Task",
                onAction: () => {
                  appState.screen = "task";
                  renderApp();
                },
              }
            : {
                title: "No active transaction to review",
                description:
                  "Connect your own agent via dryrun-mcp (or run dryrun begin/write), then refresh to review. Only edits made through Dryrun tools are protected.",
                actionLabel: "Refresh",
                onAction: () => {
                  refreshState();
                },
              }
        )
      );
      return;
    }

    main.appendChild(
      renderReviewScreen({
        tx: appState.tx,
        activeFileId: appState.activeFileId || appState.tx.files[0]?.id,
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
        onCommitSelected: async () => {
          const selected = appState.tx.files.filter((f) => f.selected);
          const skipped = appState.tx.files.filter((f) => !f.selected);
          const selectedPaths = selected.map((f) => f.rawPath);
          try {
            const res = await apiJson(
              `/api/transactions/${encodeURIComponent(appState.tx.id)}/commit`,
              {
                method: "POST",
                body: JSON.stringify({ selectedPaths }),
              }
            );
            if (!res.ok && res.conflicts && res.conflicts.length > 0) {
              appState.errorWhat = `Commit blocked by conflict(s): ${res.conflicts.join(", ")}`;
              appState.errorNext =
                "Resolve conflicts with 'dryrun resolve' or rollback this transaction.";
              appState.viewMode = "error";
              renderApp();
              return;
            }
            appState.result = {
              txId: res.txId,
              workspace: res.workspace,
              outcome: "committed",
              committed: selected,
              skipped,
            };
            appState.tx = null;
            appState.screen = "result";
            await refreshState();
            appState.screen = "result";
            renderApp();
          } catch (err) {
            appState.errorWhat = err.message || "Commit failed.";
            appState.errorNext = "Inspect the transaction state and retry.";
            appState.viewMode = "error";
            renderApp();
          }
        },
        onRollback: async () => {
          try {
            const res = await apiJson(
              `/api/transactions/${encodeURIComponent(appState.tx.id)}/rollback`,
              { method: "POST" }
            );
            appState.result = {
              txId: res.txId,
              workspace: res.workspace,
              outcome: "rolled_back",
              committed: [],
              skipped: appState.tx.files,
            };
            appState.tx = null;
            await refreshState();
            appState.screen = "result";
            renderApp();
          } catch (err) {
            appState.errorWhat = err.message || "Rollback failed.";
            appState.errorNext = "Retry or check transaction history.";
            appState.viewMode = "error";
            renderApp();
          }
        },
      })
    );
  } else if (appState.screen === "result") {
    if (!appState.result) {
      appState.screen = appState.agentEnabled ? "task" : "review";
      renderApp();
      return;
    }
    main.appendChild(
      renderResultScreen({
        result: appState.result,
        onUndo: async () => {
          try {
            await apiJson(
              `/api/transactions/${encodeURIComponent(appState.result.txId)}/undo`,
              { method: "POST" }
            );
            await refreshState();
          } catch (err) {
            appState.errorWhat = err.message || "Undo failed.";
            appState.errorNext = "Check transaction history and retry.";
            appState.viewMode = "error";
            renderApp();
          }
        },
        onNewTask: appState.agentEnabled
          ? () => {
              appState.screen = "task";
              renderApp();
            }
          : null,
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
        onInspect: async (txId) => {
          try {
            const review = await apiJson(
              `/api/transactions/${encodeURIComponent(txId)}/review`
            );
            appState.tx = review;
            appState.activeFileId = review.files[0]?.id || null;
            appState.screen = "review";
            renderApp();
          } catch (err) {
            appState.errorWhat = err.message || "Failed to load transaction review.";
            appState.errorNext = "Select an active transaction or refresh workspace state.";
            appState.viewMode = "error";
            renderApp();
          }
        },
        onUndo: async (txId) => {
          try {
            await apiJson(
              `/api/transactions/${encodeURIComponent(txId)}/undo`,
              { method: "POST" }
            );
            await refreshState();
          } catch (err) {
            appState.errorWhat = err.message || "Undo failed.";
            appState.errorNext = "Check transaction state and retry.";
            appState.viewMode = "error";
            renderApp();
          }
        },
        onNewTask: appState.agentEnabled
          ? () => {
              appState.screen = "task";
              renderApp();
            }
          : null,
        onRefresh: () => {
          refreshState();
        },
      })
    );
  }
}

initTheme();
renderApp();
refreshState();
