import { createButton, createCard, createFileRow, createRiskBadge } from "../components.js";

/**
 * Renders the Result screen after a commit or rollback.
 * @param {object} opts
 * @param {any} opts.result
 * @param {() => void} opts.onUndo
 * @param {() => void} opts.onNewTask
 * @param {() => void} opts.onViewHistory
 * @returns {HTMLElement}
 */
export function renderResultScreen({ result, onUndo, onNewTask, onViewHistory }) {
  const root = document.createElement("div");
  root.className = "screen-stack screen-narrow";

  const head = document.createElement("div");
  const kicker = document.createElement("p");
  kicker.className = "screen-kicker";
  kicker.textContent = `[ 04 / result · ${result.txId} ]`;

  const title = document.createElement("h1");
  title.className = "screen-title";
  title.textContent =
    result.outcome === "rolled_back"
      ? "Transaction rolled back. Real folder untouched."
      : `Committed ${result.committed.length} file(s) to workspace.`;

  const sub = document.createElement("p");
  sub.className = "screen-subtitle";
  sub.textContent =
    result.outcome === "rolled_back"
      ? "All staged shadow edits were discarded."
      : `${result.skipped.length} unapproved file(s) were skipped.`;

  head.append(kicker, title, sub);
  root.appendChild(head);

  const body = document.createElement("div");
  body.className = "screen-stack";

  const statusRow = document.createElement("div");
  statusRow.className = "gallery-row";
  statusRow.appendChild(
    createRiskBadge({
      kind: result.outcome === "rolled_back" ? "neutral" : "safe",
      label: result.outcome === "rolled_back" ? "Rolled Back" : "Committed Safely",
    })
  );
  body.appendChild(statusRow);

  if (result.committed.length > 0) {
    const list = document.createElement("div");
    list.className = "dr-file-list";
    for (const file of result.committed) {
      list.appendChild(
        createFileRow({
          action: file.action,
          fileType: file.fileType,
          path: file.path,
          summary: file.summary,
          delta: file.delta,
        })
      );
    }
    body.appendChild(list);
  }

  const actions = [
    createButton({
      label: "View History",
      variant: "secondary",
      onClick: onViewHistory,
    }),
  ];

  if (onNewTask) {
    actions.push(
      createButton({
        label: "New Task",
        variant: "primary",
        onClick: onNewTask,
      })
    );
  }

  if (result.outcome === "committed") {
    actions.unshift(
      createButton({
        label: "Undo Commit",
        variant: "danger",
        onClick: onUndo,
      })
    );
  }

  root.appendChild(
    createCard({
      title: `Outcome for ${result.txId}`,
      subtitle: result.workspace,
      body,
      actions,
    })
  );

  return root;
}
