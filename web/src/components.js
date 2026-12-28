import { createIcon } from "./icons.js";

let idCounter = 0;
function nextId(prefix) {
  idCounter += 1;
  return `${prefix}-${idCounter}`;
}

/**
 * Creates an accessible button element.
 * @param {object} opts
 * @param {string} opts.label
 * @param {"primary" | "secondary" | "ghost" | "danger"} [opts.variant="secondary"]
 * @param {"sm" | "md"} [opts.size="md"]
 * @param {string} [opts.icon]
 * @param {boolean} [opts.disabled=false]
 * @param {boolean} [opts.loading=false]
 * @param {() => void} [opts.onClick]
 * @returns {HTMLButtonElement}
 */
export function createButton({
  label,
  variant = "secondary",
  size = "md",
  icon,
  disabled = false,
  loading = false,
  onClick,
}) {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = `dr-btn dr-btn--${variant} dr-btn--${size}`;
  btn.disabled = disabled || loading;

  if (loading) {
    btn.setAttribute("aria-busy", "true");
    const spinner = document.createElement("span");
    spinner.className = "dr-spinner";
    spinner.setAttribute("aria-hidden", "true");
    btn.appendChild(spinner);
  } else if (icon) {
    btn.appendChild(createIcon(icon, size === "sm" ? 14 : 16));
  }

  const text = document.createElement("span");
  text.textContent = label;
  btn.appendChild(text);

  if (onClick) {
    btn.addEventListener("click", onClick);
  }
  return btn;
}

/**
 * Creates a labeled input field with hint/error wiring.
 * @param {object} opts
 * @param {string} opts.label
 * @param {string} [opts.value=""]
 * @param {string} [opts.placeholder=""]
 * @param {string} [opts.hint]
 * @param {string} [opts.error]
 * @param {string} [opts.icon]
 * @param {boolean} [opts.disabled=false]
 * @param {boolean} [opts.readOnly=false]
 * @param {(val: string) => void} [opts.onInput]
 * @returns {{ root: HTMLDivElement, input: HTMLInputElement }}
 */
export function createInputField({
  label,
  value = "",
  placeholder = "",
  hint,
  error,
  icon,
  disabled = false,
  readOnly = false,
  onInput,
}) {
  const inputId = nextId("dr-input");
  const descIds = [];

  const root = document.createElement("div");
  root.className = "dr-field";

  const labelEl = document.createElement("label");
  labelEl.className = "dr-label";
  labelEl.htmlFor = inputId;
  labelEl.textContent = label;
  root.appendChild(labelEl);

  const wrap = document.createElement("div");
  wrap.className = "dr-input-wrap";

  if (icon) {
    const iconSlot = document.createElement("span");
    iconSlot.className = "dr-input-icon";
    iconSlot.appendChild(createIcon(icon, 16));
    wrap.appendChild(iconSlot);
  }

  const input = document.createElement("input");
  input.id = inputId;
  input.type = "text";
  input.className = icon ? "dr-input dr-input--with-icon" : "dr-input";
  input.value = value;
  input.placeholder = placeholder;
  input.disabled = disabled;
  input.readOnly = readOnly;

  if (error) {
    input.setAttribute("aria-invalid", "true");
  }
  if (onInput) {
    input.addEventListener("input", () => onInput(input.value));
  }

  wrap.appendChild(input);
  root.appendChild(wrap);

  if (hint) {
    const hintId = nextId("dr-hint");
    descIds.push(hintId);
    const hintEl = document.createElement("p");
    hintEl.id = hintId;
    hintEl.className = "dr-hint";
    hintEl.textContent = hint;
    root.appendChild(hintEl);
  }

  if (error) {
    const errId = nextId("dr-err");
    descIds.push(errId);
    const errEl = document.createElement("p");
    errEl.id = errId;
    errEl.className = "dr-error";
    errEl.setAttribute("role", "alert");
    errEl.textContent = error;
    root.appendChild(errEl);
  }

  if (descIds.length > 0) {
    input.setAttribute("aria-describedby", descIds.join(" "));
  }

  return { root, input };
}

/**
 * Creates a structured card surface.
 * @param {object} opts
 * @param {string} opts.title
 * @param {string} [opts.subtitle]
 * @param {HTMLElement | string} opts.body
 * @param {HTMLElement[]} [opts.actions]
 * @param {"default" | "subtle"} [opts.variant="default"]
 * @returns {HTMLElement}
 */
export function createCard({
  title,
  subtitle,
  body,
  actions = [],
  variant = "default",
}) {
  const card = document.createElement("section");
  card.className = variant === "subtle" ? "dr-card dr-card--subtle" : "dr-card";

  const header = document.createElement("div");
  header.className = "dr-card__header";

  const headingWrap = document.createElement("div");
  const titleEl = document.createElement("h3");
  titleEl.className = "dr-card__title";
  titleEl.textContent = title;
  headingWrap.appendChild(titleEl);

  if (subtitle) {
    const subEl = document.createElement("p");
    subEl.className = "dr-card__subtitle";
    subEl.textContent = subtitle;
    headingWrap.appendChild(subEl);
  }
  header.appendChild(headingWrap);
  card.appendChild(header);

  const bodyEl = document.createElement("div");
  bodyEl.className = "dr-card__body";
  if (typeof body === "string") {
    bodyEl.textContent = body;
  } else {
    bodyEl.appendChild(body);
  }
  card.appendChild(bodyEl);

  if (actions.length > 0) {
    const footer = document.createElement("div");
    footer.className = "dr-card__footer";
    for (const action of actions) {
      footer.appendChild(action);
    }
    card.appendChild(footer);
  }

  return card;
}

const RISK_META = {
  "many-deletions": {
    label: "Many Deletions",
    tone: "danger",
    icon: "trash",
  },
  "formulas-replaced": {
    label: "Formulas Replaced",
    tone: "warn",
    icon: "table",
  },
  "large-rewrite": {
    label: "Large Rewrite",
    tone: "warn",
    icon: "edit",
  },
  "likely-secret": {
    label: "Likely Secret",
    tone: "danger",
    icon: "key",
  },
  safe: {
    label: "No Risks Flagged",
    tone: "safe",
    icon: "check",
  },
  neutral: {
    label: "Info",
    tone: "neutral",
    icon: "shieldAlert",
  },
};

/**
 * Creates a risk badge that always pairs an icon with explicit text.
 * @param {object} opts
 * @param {keyof typeof RISK_META} opts.kind
 * @param {string} [opts.label]
 * @param {string} [opts.title]
 * @returns {HTMLSpanElement}
 */
export function createRiskBadge({ kind, label, title }) {
  const meta = RISK_META[kind] ?? RISK_META.neutral;
  const badge = document.createElement("span");
  badge.className = `dr-badge dr-badge--${meta.tone}`;
  if (title) {
    badge.title = title;
  }
  badge.appendChild(createIcon(meta.icon, 13));
  const text = document.createElement("span");
  text.textContent = label ?? meta.label;
  badge.appendChild(text);
  return badge;
}

const ACTION_META = {
  added: { tag: "[+]", label: "Added", icon: "plus" },
  modified: { tag: "[~]", label: "Modified", icon: "edit" },
  renamed: { tag: "[R]", label: "Renamed", icon: "arrowRight" },
  deleted: { tag: "[-]", label: "Deleted", icon: "trash" },
};

const FILE_TYPE_ICON = {
  text: "fileText",
  xlsx: "table",
  pdf: "fileCode",
  folder: "folder",
};

/**
 * Creates a file row for a staged shadow change.
 * @param {object} opts
 * @param {"added" | "modified" | "renamed" | "deleted"} opts.action
 * @param {"text" | "xlsx" | "pdf" | "folder"} [opts.fileType="text"]
 * @param {string} opts.path
 * @param {string} opts.summary
 * @param {string} [opts.delta]
 * @param {boolean} [opts.selectable=false]
 * @param {boolean} [opts.selected=false]
 * @param {boolean} [opts.conflict=false]
 * @param {boolean} [opts.disabled=false]
 * @param {(checked: boolean) => void} [opts.onToggle]
 * @returns {HTMLDivElement}
 */
export function createFileRow({
  action,
  fileType = "text",
  path,
  summary,
  delta,
  selectable = false,
  selected = false,
  conflict = false,
  disabled = false,
  onToggle,
}) {
  const actionMeta = ACTION_META[action] ?? ACTION_META.modified;
  const row = document.createElement("div");
  row.className = "dr-file-row";
  if (selected) row.classList.add("dr-file-row--selected");
  if (conflict) row.classList.add("dr-file-row--conflict");
  if (disabled) row.classList.add("dr-file-row--disabled");

  if (selectable) {
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.className = "dr-checkbox";
    cb.checked = selected;
    cb.disabled = disabled;
    cb.setAttribute("aria-label", `Select ${path}`);
    cb.addEventListener("change", () => {
      row.classList.toggle("dr-file-row--selected", cb.checked);
      if (onToggle) onToggle(cb.checked);
    });
    row.appendChild(cb);
  } else {
    const spacer = document.createElement("span");
    spacer.setAttribute("aria-hidden", "true");
    row.appendChild(spacer);
  }

  const tag = document.createElement("span");
  tag.className = `dr-action-tag dr-action-tag--${action}`;
  tag.textContent = actionMeta.tag;
  tag.title = actionMeta.label;
  tag.setAttribute("aria-label", actionMeta.label);
  row.appendChild(tag);

  const main = document.createElement("div");
  main.className = "dr-file-row__main";

  const pathEl = document.createElement("span");
  pathEl.className = "dr-file-row__path";
  pathEl.textContent = path;
  main.appendChild(pathEl);

  const summaryEl = document.createElement("span");
  summaryEl.className = "dr-file-row__summary";
  summaryEl.textContent = summary;
  main.appendChild(summaryEl);

  row.appendChild(main);

  const meta = document.createElement("div");
  meta.className = "dr-file-row__meta";
  meta.appendChild(createIcon(FILE_TYPE_ICON[fileType] ?? "fileText", 15));
  if (conflict) {
    meta.appendChild(
      createRiskBadge({ kind: "neutral", label: "Conflict" })
    );
  }
  if (delta) {
    const deltaEl = document.createElement("span");
    deltaEl.textContent = delta;
    meta.appendChild(deltaEl);
  }
  row.appendChild(meta);

  return row;
}

/**
 * Creates an accessible modal dialog with focus restoration.
 * @param {object} opts
 * @param {string} opts.title
 * @param {string} [opts.description]
 * @param {HTMLElement | string} opts.body
 * @param {string} [opts.confirmLabel="Confirm"]
 * @param {string} [opts.cancelLabel="Cancel"]
 * @param {"primary" | "danger"} [opts.confirmVariant="primary"]
 * @param {() => void} [opts.onConfirm]
 * @returns {{ dialog: HTMLDialogElement, open: () => void, close: () => void }}
 */
export function createDialog({
  title,
  description,
  body,
  confirmLabel = "Confirm",
  cancelLabel = "Cancel",
  confirmVariant = "primary",
  onConfirm,
}) {
  const titleId = nextId("dr-dlg-title");
  const descId = description ? nextId("dr-dlg-desc") : null;
  let lastFocused = null;

  const dialog = document.createElement("dialog");
  dialog.className = "dr-dialog";
  dialog.setAttribute("aria-labelledby", titleId);
  if (descId) {
    dialog.setAttribute("aria-describedby", descId);
  }

  const header = document.createElement("div");
  header.className = "dr-dialog__header";

  const titleWrap = document.createElement("div");
  const titleEl = document.createElement("h2");
  titleEl.id = titleId;
  titleEl.className = "dr-dialog__title";
  titleEl.textContent = title;
  titleWrap.appendChild(titleEl);

  if (description && descId) {
    const descEl = document.createElement("p");
    descEl.id = descId;
    descEl.className = "dr-dialog__desc";
    descEl.textContent = description;
    titleWrap.appendChild(descEl);
  }
  header.appendChild(titleWrap);

  const close = () => {
    dialog.close();
    if (lastFocused instanceof HTMLElement) {
      lastFocused.focus();
    }
  };

  const closeBtn = createButton({
    label: "Close",
    variant: "ghost",
    size: "sm",
    icon: "x",
    onClick: close,
  });
  closeBtn.setAttribute("aria-label", "Close dialog");
  header.appendChild(closeBtn);
  dialog.appendChild(header);

  const bodyEl = document.createElement("div");
  bodyEl.className = "dr-dialog__body";
  if (typeof body === "string") {
    bodyEl.textContent = body;
  } else {
    bodyEl.appendChild(body);
  }
  dialog.appendChild(bodyEl);

  const footer = document.createElement("div");
  footer.className = "dr-dialog__footer";
  footer.appendChild(
    createButton({
      label: cancelLabel,
      variant: "secondary",
      onClick: close,
    })
  );
  footer.appendChild(
    createButton({
      label: confirmLabel,
      variant: confirmVariant,
      onClick: () => {
        if (onConfirm) onConfirm();
        close();
      },
    })
  );
  dialog.appendChild(footer);

  dialog.addEventListener("click", (event) => {
    if (event.target === dialog) {
      close();
    }
  });

  dialog.addEventListener("cancel", () => {
    if (lastFocused instanceof HTMLElement) {
      requestAnimationFrame(() => lastFocused.focus());
    }
  });

  const open = () => {
    lastFocused = document.activeElement;
    if (!dialog.isConnected) {
      document.body.appendChild(dialog);
    }
    dialog.showModal();
  };

  return { dialog, open, close };
}
