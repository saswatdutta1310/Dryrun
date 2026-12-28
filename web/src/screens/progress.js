import { createButton, createCard } from "../components.js";
import { createIcon } from "../icons.js";

/**
 * Renders the Progress screen while the shadow workspace executes.
 * @param {object} opts
 * @param {string} opts.txId
 * @param {string} opts.task
 * @param {string[]} opts.steps
 * @param {number} opts.completedSteps
 * @param {() => void} opts.onOpenReview
 * @param {() => void} opts.onCancel
 * @returns {HTMLElement}
 */
export function renderProgressScreen({
  txId,
  task,
  steps,
  completedSteps,
  onOpenReview,
  onCancel,
}) {
  const root = document.createElement("div");
  root.className = "screen-stack screen-narrow";

  const head = document.createElement("div");
  const kicker = document.createElement("p");
  kicker.className = "screen-kicker";
  kicker.textContent = `[ 02 / progress · ${txId} ]`;
  const title = document.createElement("h1");
  title.className = "screen-title";
  title.textContent =
    completedSteps >= steps.length
      ? "Shadow changes ready for review."
      : "Staging changes in shadow workspace…";
  const sub = document.createElement("p");
  sub.className = "screen-subtitle";
  sub.textContent = task;
  head.append(kicker, title, sub);
  root.appendChild(head);

  const body = document.createElement("div");
  body.className = "screen-stack";

  const bar = document.createElement("div");
  bar.className = "progress-bar";
  bar.setAttribute("role", "progressbar");
  bar.setAttribute("aria-valuemin", "0");
  bar.setAttribute("aria-valuemax", String(steps.length));
  bar.setAttribute("aria-valuenow", String(completedSteps));
  const fill = document.createElement("div");
  fill.className = "progress-bar__fill";
  const pct = steps.length === 0 ? 100 : Math.round((completedSteps / steps.length) * 100);
  fill.style.width = `${pct}%`;
  bar.appendChild(fill);
  body.appendChild(bar);

  const list = document.createElement("ul");
  list.className = "progress-list";

  steps.forEach((stepText, idx) => {
    const li = document.createElement("li");
    const isDone = idx < completedSteps;
    const isActive = idx === completedSteps && completedSteps < steps.length;
    li.className = isDone
      ? "progress-step progress-step--done"
      : isActive
        ? "progress-step progress-step--active"
        : "progress-step progress-step--pending";

    if (isDone) {
      li.appendChild(createIcon("check", 16));
    } else if (isActive) {
      const spin = document.createElement("span");
      spin.className = "dr-spinner";
      spin.setAttribute("aria-hidden", "true");
      li.appendChild(spin);
    } else {
      li.appendChild(createIcon("fileText", 16));
    }

    const label = document.createElement("span");
    label.textContent = stepText;
    li.appendChild(label);
    list.appendChild(li);
  });

  body.appendChild(list);

  const actions = [
    createButton({
      label: "Rollback & Cancel",
      variant: "danger",
      onClick: onCancel,
    }),
  ];
  if (completedSteps >= steps.length) {
    actions.push(
      createButton({
        label: "Open Review Card",
        variant: "primary",
        icon: "arrowRight",
        onClick: onOpenReview,
      })
    );
  }

  root.appendChild(
    createCard({
      title: `Transaction ${txId}`,
      subtitle: `${completedSteps} of ${steps.length} steps complete — real folder untouched`,
      body,
      actions,
    })
  );

  return root;
}
