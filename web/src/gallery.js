import {
  createButton,
  createCard,
  createDialog,
  createFileRow,
  createInputField,
  createRiskBadge,
} from "./components.js";
import { createIcon } from "./icons.js";
import { getTheme, initTheme, toggleTheme } from "./theme.js";

function renderHeader() {
  const markSlot = document.getElementById("brand-mark");
  if (markSlot) {
    markSlot.appendChild(createIcon("mark", 18));
  }

  const controls = document.getElementById("theme-controls");
  if (!controls) return;

  const updateThemeButton = () => {
    controls.replaceChildren();
    const current = getTheme();
    const next = current === "dark" ? "light" : "dark";
    const btn = createButton({
      label: `Theme: ${current === "dark" ? "Dark" : "Light"}`,
      variant: "secondary",
      size: "sm",
      icon: current === "dark" ? "moon" : "sun",
      onClick: () => {
        toggleTheme();
        updateThemeButton();
      },
    });
    btn.setAttribute("aria-label", `Switch to ${next} theme`);
    controls.appendChild(btn);
  };

  updateThemeButton();
}

function renderTokens() {
  const host = document.getElementById("token-swatches");
  if (!host) return;

  const tokens = [
    { name: "--bg-canvas", desc: "Page background", varName: "var(--bg-canvas)" },
    { name: "--bg-surface", desc: "Elevated card & input", varName: "var(--bg-surface)" },
    { name: "--accent", desc: "Primary action accent", varName: "var(--accent)" },
    { name: "--tone-add-bg", desc: "Added file surface", varName: "var(--tone-add-bg)" },
    { name: "--tone-mod-bg", desc: "Modified / warning surface", varName: "var(--tone-mod-bg)" },
    { name: "--tone-del-bg", desc: "Deleted / danger surface", varName: "var(--tone-del-bg)" },
  ];

  for (const t of tokens) {
    const card = document.createElement("div");
    card.className = "swatch";
    const chip = document.createElement("div");
    chip.className = "swatch__chip";
    chip.style.background = t.varName;
    const meta = document.createElement("div");
    meta.className = "swatch__meta";
    const name = document.createElement("span");
    name.className = "swatch__name";
    name.textContent = t.name;
    const desc = document.createElement("span");
    desc.className = "swatch__desc";
    desc.textContent = t.desc;
    meta.append(name, desc);
    card.append(chip, meta);
    host.appendChild(card);
  }
}

function renderButtons() {
  const host = document.getElementById("button-gallery");
  if (!host) return;

  const variants = ["primary", "secondary", "ghost", "danger"];
  for (const variant of variants) {
    const row = document.createElement("div");
    row.className = "gallery-row";
    row.append(
      createButton({ label: "Default", variant, icon: "check" }),
      createButton({ label: "Small", variant, size: "sm" }),
      createButton({ label: "Loading", variant, loading: true }),
      createButton({ label: "Disabled", variant, disabled: true })
    );
    host.appendChild(
      createCard({
        title: `Variant: ${variant}`,
        subtitle: "Default, small, loading, and disabled states",
        body: row,
        variant: "subtle",
      })
    );
  }
}

function renderInputs() {
  const host = document.getElementById("input-gallery");
  if (!host) return;

  const filter = createInputField({
    label: "Filter staged files",
    placeholder: "e.g. budgets/*.xlsx",
    icon: "search",
    hint: "Supports workspace-relative glob patterns.",
  });

  const valid = createInputField({
    label: "Transaction ID",
    value: "tx-1",
    readOnly: true,
    hint: "Read-only identifier for the active shadow workspace.",
  });

  const invalid = createInputField({
    label: "Destination path",
    value: "../outside/secret.txt",
    error: "Parent traversal (..) is not allowed outside the workspace root.",
  });

  const disabled = createInputField({
    label: "Locked workspace root",
    value: "/home/user/meadowbrook-docs",
    disabled: true,
  });

  host.append(filter.root, valid.root, invalid.root, disabled.root);
}

function renderBadges() {
  const host = document.getElementById("badge-gallery");
  if (!host) return;

  const kinds = [
    { kind: "safe", title: "No destructive or secret risks detected" },
    { kind: "many-deletions", title: "24 lines removed in notes.txt" },
    { kind: "formulas-replaced", title: "Summary!B2 replaced formula with static value" },
    { kind: "large-rewrite", title: "120 lines changed in report.md" },
    { kind: "likely-secret", title: "Possible API token added in env.txt" },
    { kind: "neutral", label: "Untrusted Data", title: "File contents are untrusted data" },
  ];

  for (const item of kinds) {
    host.appendChild(createRiskBadge(item));
  }
}

function renderFileRows() {
  const host = document.getElementById("file-gallery");
  if (!host) return;

  const list = document.createElement("div");
  list.className = "dr-file-list";

  const rows = [
    {
      action: "added",
      fileType: "text",
      path: "budgets/q1_notes.txt",
      summary: "Added text file (142 bytes).",
      delta: "+6 lines",
      selectable: true,
      selected: true,
    },
    {
      action: "modified",
      fileType: "xlsx",
      path: "budgets/Q1_2025_Expenses (Master).xlsx",
      summary: "Modified spreadsheet (Summary!B2 formula replaced by value).",
      delta: "2 cells",
      selectable: true,
      selected: true,
    },
    {
      action: "renamed",
      fileType: "pdf",
      path: "archive/invoice_2025_001.pdf -> receipts/invoice_2025_001.pdf",
      summary: "Renamed PDF (1 page, identical content).",
      delta: "1.4 KB",
      selectable: true,
    },
    {
      action: "modified",
      fileType: "text",
      path: "notes.txt",
      summary: "Modified on both host and shadow workspace.",
      delta: "+1/-1",
      conflict: true,
      selectable: true,
    },
    {
      action: "deleted",
      fileType: "text",
      path: "misc/untitled (1).txt",
      summary: "Marked for deletion.",
      delta: "-1 line",
      disabled: true,
      selectable: true,
    },
  ];

  for (const r of rows) {
    list.appendChild(createFileRow(r));
  }
  host.appendChild(list);
}

function renderCardsAndDialogs() {
  const host = document.getElementById("card-dialog-gallery");
  const statusEl = document.getElementById("dialog-status");
  if (!host) return;

  const setStatus = (msg) => {
    if (statusEl) statusEl.textContent = msg;
  };

  const confirmDialog = createDialog({
    title: "Commit shadow transaction tx-1?",
    description: "This will apply 3 selected changes to the real workspace folder.",
    body: "You can undo this commit later with `dryrun undo tx-1`, which creates a reviewable inverse transaction.",
    confirmLabel: "Commit Changes",
    cancelLabel: "Keep Reviewing",
    confirmVariant: "primary",
    onConfirm: () => setStatus("Confirmed: committed tx-1 (simulated in gallery)."),
  });

  const riskDialog = createDialog({
    title: "Resolve risk flags before committing",
    description: "2 risk flags were raised during preview.",
    body: "budgets/Q1_2025_Expenses (Master).xlsx replaced formula =SUM(A1:A10) with static value 100, and notes.txt has a host conflict.",
    confirmLabel: "Discard Transaction",
    cancelLabel: "Back to Review",
    confirmVariant: "danger",
    onConfirm: () => setStatus("Confirmed: rolled back tx-1 (simulated in gallery)."),
  });

  const reviewBody = document.createElement("div");
  reviewBody.className = "gallery-row";
  reviewBody.append(
    createRiskBadge({ kind: "formulas-replaced" }),
    createRiskBadge({ kind: "likely-secret" })
  );

  const reviewCard = createCard({
    title: "Review Card · tx-1",
    subtitle: "3 files changed: 1 added, 1 modified, 1 renamed",
    body: reviewBody,
    actions: [
      createButton({
        label: "Inspect Risk Dialog",
        variant: "danger",
        onClick: () => riskDialog.open(),
      }),
      createButton({
        label: "Open Commit Dialog",
        variant: "primary",
        icon: "check",
        onClick: () => confirmDialog.open(),
      }),
    ],
  });

  host.appendChild(reviewCard);
}

initTheme();
renderHeader();
renderTokens();
renderButtons();
renderInputs();
renderBadges();
renderFileRows();
renderCardsAndDialogs();
