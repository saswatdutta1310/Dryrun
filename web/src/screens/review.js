import {
  createButton,
  createCard,
  createDialog,
  createFileRow,
  createRiskBadge,
} from "../components.js";

/**
 * Renders the centerpiece Review screen:
 * plain summary, risk flags, selectable file list (approve all or some),
 * side-by-side diffs, and spreadsheet cell diffs.
 *
 * All file names, contents, and cell values are inserted via textContent only.
 * @param {object} opts
 * @param {any} opts.tx
 * @param {string} opts.activeFileId
 * @param {(fileId: string) => void} opts.onSelectFile
 * @param {(fileId: string, selected: boolean) => void} opts.onToggleApprove
 * @param {(approveAll: boolean) => void} opts.onSetAllApproved
 * @param {() => void} opts.onCommitSelected
 * @param {() => void} opts.onRollback
 * @returns {HTMLElement}
 */
export function renderReviewScreen({
  tx,
  activeFileId,
  onSelectFile,
  onToggleApprove,
  onSetAllApproved,
  onCommitSelected,
  onRollback,
}) {
  const root = document.createElement("div");
  root.className = "screen-stack";

  const selectedCount = tx.files.filter((f) => f.selected).length;
  const totalCount = tx.files.length;

  // Header
  const head = document.createElement("div");
  head.className = "screen-head";

  const headText = document.createElement("div");
  const kicker = document.createElement("p");
  kicker.className = "screen-kicker";
  kicker.textContent = `[ 03 / review card · ${tx.id} ]`;
  const title = document.createElement("h1");
  title.className = "screen-title";
  title.textContent = tx.headline;
  const sub = document.createElement("p");
  sub.className = "screen-subtitle";
  sub.textContent = `Workspace: ${tx.workspace} · ${selectedCount} of ${totalCount} file(s) approved for commit.`;
  headText.append(kicker, title, sub);

  const headActions = document.createElement("div");
  headActions.className = "gallery-row";
  headActions.append(
    createButton({
      label: "Rollback",
      variant: "danger",
      onClick: onRollback,
    }),
    createButton({
      label: `Approve Selected (${selectedCount})`,
      variant: "primary",
      icon: "check",
      disabled: selectedCount === 0,
      onClick: () => {
        const confirmDialog = createDialog({
          title: `Commit ${selectedCount} of ${totalCount} change(s)?`,
          description: `Transaction ${tx.id} will update ${tx.workspace}.`,
          body:
            selectedCount < totalCount
              ? `${totalCount - selectedCount} unapproved file(s) will be skipped and left untouched.`
              : "All staged changes will be applied. You can undo this commit later from History.",
          confirmLabel: "Commit Approved Changes",
          cancelLabel: "Keep Reviewing",
          confirmVariant: "primary",
          onConfirm: onCommitSelected,
        });
        confirmDialog.open();
      },
    })
  );

  head.append(headText, headActions);
  root.appendChild(head);

  // Risk flags
  const riskWrap = document.createElement("div");
  riskWrap.className = "review-risk-list";
  if (tx.riskFlags.length === 0) {
    riskWrap.appendChild(createRiskBadge({ kind: "safe" }));
  } else {
    for (const flag of tx.riskFlags) {
      const item = document.createElement("div");
      item.className = "review-risk-item";
      item.appendChild(createRiskBadge({ kind: flag.kind }));
      const reasonEl = document.createElement("span");
      reasonEl.textContent = flag.reason;
      item.appendChild(reasonEl);
      riskWrap.appendChild(item);
    }
  }
  root.appendChild(
    createCard({
      title: "Risk Flags",
      subtitle: "Detected deterministically from diff data (secrets are never displayed)",
      body: riskWrap,
      variant: "subtle",
    })
  );

  // Split: File list (left) + Side-by-side / Spreadsheet diff (right)
  const split = document.createElement("div");
  split.className = "review-split";

  const leftCol = document.createElement("div");
  const toolbar = document.createElement("div");
  toolbar.className = "review-toolbar";

  const countLabel = document.createElement("span");
  countLabel.className = "gallery-section__meta";
  countLabel.textContent = `${selectedCount}/${totalCount} approved`;

  const selBtns = document.createElement("div");
  selBtns.className = "gallery-row";
  selBtns.append(
    createButton({
      label: "Approve All",
      variant: "secondary",
      size: "sm",
      onClick: () => onSetAllApproved(true),
    }),
    createButton({
      label: "Approve None",
      variant: "ghost",
      size: "sm",
      onClick: () => onSetAllApproved(false),
    })
  );
  toolbar.append(countLabel, selBtns);
  leftCol.appendChild(toolbar);

  const list = document.createElement("div");
  list.className = "dr-file-list";
  for (const file of tx.files) {
    const row = createFileRow({
      action: file.action,
      fileType: file.fileType,
      path: file.path,
      summary: file.summary,
      delta: file.delta,
      selectable: true,
      selected: file.selected,
      conflict: file.conflict,
      onToggle: (checked) => onToggleApprove(file.id, checked),
    });
    row.style.cursor = "pointer";
    if (file.id === activeFileId) {
      row.style.boxShadow = "inset 3px 0 0 var(--accent)";
    }
    row.addEventListener("click", (event) => {
      if (event.target instanceof HTMLInputElement) return;
      onSelectFile(file.id);
    });
    list.appendChild(row);
  }
  leftCol.appendChild(list);

  const rightCol = document.createElement("div");
  const activeFile = tx.files.find((f) => f.id === activeFileId) ?? tx.files[0];
  if (activeFile) {
    rightCol.appendChild(renderInspector(activeFile));
  }

  split.append(leftCol, rightCol);
  root.appendChild(split);

  return root;
}

function renderInspector(file) {
  if (file.sheetDiffs) {
    const wrap = document.createElement("div");
    wrap.className = "xlsx-table-wrap";

    const table = document.createElement("table");
    table.className = "xlsx-table";

    const thead = document.createElement("thead");
    const headRow = document.createElement("tr");
    for (const col of ["Sheet", "Cell", "Original", "Shadow", "Change"]) {
      const th = document.createElement("th");
      th.textContent = col;
      headRow.appendChild(th);
    }
    thead.appendChild(headRow);
    table.appendChild(thead);

    const tbody = document.createElement("tbody");
    for (const cell of file.sheetDiffs) {
      const tr = document.createElement("tr");

      const tdSheet = document.createElement("td");
      tdSheet.textContent = cell.sheet;

      const tdCell = document.createElement("td");
      tdCell.className = "mono";
      tdCell.textContent = cell.cell;

      const tdOld = document.createElement("td");
      tdOld.textContent = cell.oldValue;
      if (cell.oldFormula) {
        const f = document.createElement("span");
        f.className = "xlsx-formula";
        f.textContent = cell.oldFormula;
        tdOld.appendChild(f);
      }

      const tdNew = document.createElement("td");
      tdNew.textContent = cell.newValue;
      if (cell.newFormula) {
        const f = document.createElement("span");
        f.className = "xlsx-formula";
        f.textContent = cell.newFormula;
        tdNew.appendChild(f);
      }

      const tdStatus = document.createElement("td");
      if (cell.status === "Formula replaced") {
        tdStatus.appendChild(
          createRiskBadge({ kind: "formulas-replaced", label: "Formula replaced" })
        );
      } else {
        tdStatus.appendChild(
          createRiskBadge({ kind: "neutral", label: cell.status })
        );
      }

      tr.append(tdSheet, tdCell, tdOld, tdNew, tdStatus);
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    wrap.appendChild(table);

    return createCard({
      title: file.path,
      subtitle: "Spreadsheet cell & formula diff",
      body: wrap,
    });
  }

  const sbs = file.sideBySide;
  const panes = document.createElement("div");
  panes.className = "diff-panes";

  const leftPane = document.createElement("div");
  leftPane.className = "diff-pane";
  const leftHead = document.createElement("div");
  leftHead.className = "diff-pane__head";
  leftHead.textContent = sbs.leftLabel;
  leftPane.appendChild(leftHead);

  const rightPane = document.createElement("div");
  rightPane.className = "diff-pane";
  const rightHead = document.createElement("div");
  rightHead.className = "diff-pane__head";
  rightHead.textContent = sbs.rightLabel;
  rightPane.appendChild(rightHead);

  for (const row of sbs.rows) {
    const lLine = document.createElement("div");
    lLine.className =
      row.kind === "mod"
        ? "diff-line diff-line--del"
        : row.kind === "del"
          ? "diff-line diff-line--del"
          : "diff-line";
    const lNum = document.createElement("span");
    lNum.className = "diff-line__num";
    lNum.textContent = row.oldNum;
    const lTxt = document.createElement("span");
    lTxt.textContent = row.oldText;
    lLine.append(lNum, lTxt);
    leftPane.appendChild(lLine);

    const rLine = document.createElement("div");
    rLine.className =
      row.kind === "add"
        ? "diff-line diff-line--add"
        : row.kind === "mod"
          ? "diff-line diff-line--add"
          : "diff-line";
    const rNum = document.createElement("span");
    rNum.className = "diff-line__num";
    rNum.textContent = row.newNum;
    const rTxt = document.createElement("span");
    rTxt.textContent = row.newText;
    rLine.append(rNum, rTxt);
    rightPane.appendChild(rLine);
  }

  panes.append(leftPane, rightPane);
  return createCard({
    title: file.path,
    subtitle: "Side-by-side comparison (untrusted file data)",
    body: panes,
  });
}
