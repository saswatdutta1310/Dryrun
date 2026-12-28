import { createButton, createInputField, createRiskBadge } from "../components.js";
import { renderEmptyState } from "./states.js";

/**
 * Renders the History screen with search/filter and undo/inspect actions.
 * @param {object} opts
 * @param {any[]} opts.records
 * @param {string} opts.query
 * @param {(q: string) => void} opts.onQueryChange
 * @param {(txId: string) => void} opts.onInspect
 * @param {(txId: string) => void} opts.onUndo
 * @param {(() => void) | null} opts.onNewTask
 * @param {() => void} [opts.onRefresh]
 * @returns {HTMLElement}
 */
export function renderHistoryScreen({
  records,
  query,
  onQueryChange,
  onInspect,
  onUndo,
  onNewTask,
  onRefresh,
}) {
  const root = document.createElement("div");
  root.className = "screen-stack";

  const head = document.createElement("div");
  head.className = "screen-head";
  const textWrap = document.createElement("div");
  const kicker = document.createElement("p");
  kicker.className = "screen-kicker";
  kicker.textContent = "[ 05 / history ]";
  const title = document.createElement("h1");
  title.className = "screen-title";
  title.textContent = "Transaction History";
  const sub = document.createElement("p");
  sub.className = "screen-subtitle";
  sub.textContent =
    "Inspect past shadow transactions or create an inverse undo transaction for any committed change.";
  textWrap.append(kicker, title, sub);
  head.appendChild(textWrap);
  root.appendChild(head);

  if (records.length === 0) {
    root.appendChild(
      renderEmptyState(
        onNewTask
          ? {
              title: "No transactions yet",
              description:
                "Start a new task to stage and preview changes safely in a shadow workspace.",
              actionLabel: "Start New Task",
              onAction: onNewTask,
            }
          : {
              title: "No transactions yet",
              description:
                "Connect your own agent via dryrun-mcp (or run dryrun begin/write) to stage and preview changes.",
              actionLabel: onRefresh ? "Refresh" : undefined,
              onAction: onRefresh,
            }
      )
    );
    return root;
  }

  const filterField = createInputField({
    label: "Filter history",
    value: query,
    placeholder: "Search by tx ID, workspace, or summary…",
    icon: "search",
    onInput: onQueryChange,
  });
  root.appendChild(filterField.root);

  const normalized = query.trim().toLowerCase();
  const filtered = records.filter((rec) => {
    if (!normalized) return true;
    return (
      rec.id.toLowerCase().includes(normalized) ||
      rec.state.toLowerCase().includes(normalized) ||
      rec.summary.toLowerCase().includes(normalized) ||
      rec.workspace.toLowerCase().includes(normalized)
    );
  });

  if (filtered.length === 0) {
    root.appendChild(
      renderEmptyState({
        title: "No matching transactions",
        description: `No history entries matched "${query}".`,
        actionLabel: "Clear Filter",
        onAction: () => onQueryChange(""),
      })
    );
    return root;
  }

  const list = document.createElement("div");
  list.className = "history-list";

  for (const rec of filtered) {
    const item = document.createElement("div");
    item.className = "history-item";

    const left = document.createElement("div");
    left.className = "dr-file-row__main";

    const top = document.createElement("div");
    top.className = "gallery-row";

    const idEl = document.createElement("span");
    idEl.className = "mono";
    idEl.style.fontWeight = "600";
    idEl.textContent = rec.id;

    const stateBadge = createRiskBadge({
      kind: rec.state === "COMMITTED" ? "safe" : "neutral",
      label: rec.state,
    });

    const timeEl = document.createElement("span");
    timeEl.className = "gallery-section__meta";
    timeEl.textContent = rec.timestamp;

    top.append(idEl, stateBadge, timeEl);

    const summaryEl = document.createElement("span");
    summaryEl.className = "dr-file-row__summary";
    summaryEl.textContent = `${rec.summary} · ${rec.workspace}`;

    left.append(top, summaryEl);

    const actions = document.createElement("div");
    actions.className = "gallery-row";
    actions.appendChild(
      createButton({
        label: "Inspect",
        variant: "secondary",
        size: "sm",
        onClick: () => onInspect(rec.id),
      })
    );
    if (rec.canUndo) {
      actions.appendChild(
        createButton({
          label: "Undo",
          variant: "danger",
          size: "sm",
          onClick: () => onUndo(rec.id),
        })
      );
    }

    item.append(left, actions);
    list.appendChild(item);
  }

  root.appendChild(list);
  return root;
}
