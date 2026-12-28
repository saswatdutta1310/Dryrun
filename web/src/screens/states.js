import { createButton, createRiskBadge } from "../components.js";
import { createIcon } from "../icons.js";

/**
 * Renders a calm empty state panel.
 * @param {object} opts
 * @param {string} opts.title
 * @param {string} opts.description
 * @param {string} [opts.actionLabel]
 * @param {() => void} [opts.onAction]
 * @returns {HTMLElement}
 */
export function renderEmptyState({ title, description, actionLabel, onAction }) {
  const panel = document.createElement("section");
  panel.className = "state-panel";

  const icon = createIcon("folder", 22);
  const heading = document.createElement("h2");
  heading.className = "dr-card__title";
  heading.textContent = title;

  const desc = document.createElement("p");
  desc.className = "screen-subtitle";
  desc.textContent = description;

  panel.append(icon, heading, desc);

  if (actionLabel && onAction) {
    panel.appendChild(
      createButton({
        label: actionLabel,
        variant: "primary",
        onClick: onAction,
      })
    );
  }
  return panel;
}

/**
 * Renders an accessible loading state with skeleton lines.
 * @param {object} opts
 * @param {string} opts.title
 * @param {string} opts.description
 * @returns {HTMLElement}
 */
export function renderLoadingState({ title, description }) {
  const panel = document.createElement("section");
  panel.className = "state-panel";
  panel.setAttribute("aria-busy", "true");
  panel.setAttribute("aria-live", "polite");

  const row = document.createElement("div");
  row.className = "gallery-row";
  const spinner = document.createElement("span");
  spinner.className = "dr-spinner";
  spinner.setAttribute("aria-hidden", "true");
  const heading = document.createElement("h2");
  heading.className = "dr-card__title";
  heading.textContent = title;
  row.append(spinner, heading);

  const desc = document.createElement("p");
  desc.className = "screen-subtitle";
  desc.textContent = description;

  panel.append(row, desc);

  for (const width of ["85%", "65%", "72%"]) {
    const skel = document.createElement("div");
    skel.className = "skeleton-line";
    skel.style.width = width;
    panel.appendChild(skel);
  }

  return panel;
}

/**
 * Renders an actionable error state stating what happened and what to do next.
 * @param {object} opts
 * @param {string} opts.what
 * @param {string} opts.next
 * @param {() => void} [opts.onRetry]
 * @param {() => void} [opts.onReset]
 * @returns {HTMLElement}
 */
export function renderErrorState({ what, next, onRetry, onReset }) {
  const panel = document.createElement("section");
  panel.className = "state-panel state-panel--error";
  panel.setAttribute("role", "alert");

  panel.appendChild(
    createRiskBadge({ kind: "likely-secret", label: "Action Required" })
  );

  const heading = document.createElement("h2");
  heading.className = "dr-card__title";
  heading.textContent = what;

  const nextEl = document.createElement("p");
  nextEl.className = "screen-subtitle";
  nextEl.textContent = `Next: ${next}`;

  panel.append(heading, nextEl);

  const actions = document.createElement("div");
  actions.className = "gallery-row";
  if (onRetry) {
    actions.appendChild(
      createButton({
        label: "Retry",
        variant: "primary",
        onClick: onRetry,
      })
    );
  }
  if (onReset) {
    actions.appendChild(
      createButton({
        label: "Back to Review",
        variant: "secondary",
        onClick: onReset,
      })
    );
  }
  if (actions.childElementCount > 0) {
    panel.appendChild(actions);
  }

  return panel;
}
