import { createButton, createCard, createInputField } from "../components.js";

/**
 * Renders the Task Entry screen.
 * @param {object} opts
 * @param {string} opts.workspace
 * @param {string} opts.task
 * @param {(next: { workspace: string, task: string }) => void} opts.onStart
 * @returns {HTMLElement}
 */
export function renderTaskScreen({ workspace, task, onStart }) {
  const root = document.createElement("div");
  root.className = "screen-stack screen-narrow";

  const head = document.createElement("div");
  head.innerHTML = "";
  const kicker = document.createElement("p");
  kicker.className = "screen-kicker";
  kicker.textContent = "[ 01 / task entry ]";
  const title = document.createElement("h1");
  title.className = "screen-title";
  title.textContent = "Describe what should change in the shadow workspace.";
  const sub = document.createElement("p");
  sub.className = "screen-subtitle";
  sub.textContent =
    "Dryrun runs every edit in an isolated shadow copy. Nothing touches your real folder until you inspect the review card and approve.";
  head.append(kicker, title, sub);
  root.appendChild(head);

  const formBody = document.createElement("div");
  formBody.className = "screen-stack";

  const workspaceField = createInputField({
    label: "Approved workspace folder",
    value: workspace,
    placeholder: "/path/to/folder",
    icon: "folder",
    hint: "Server access is locked to this folder at launch.",
  });

  const taskFieldWrap = document.createElement("div");
  taskFieldWrap.className = "dr-field";
  const taskLabel = document.createElement("label");
  taskLabel.className = "dr-label";
  taskLabel.htmlFor = "dryrun-task-prompt";
  taskLabel.textContent = "Task instructions";

  const textarea = document.createElement("textarea");
  textarea.id = "dryrun-task-prompt";
  textarea.className = "task-textarea";
  textarea.value = task;
  textarea.placeholder =
    "Example: Organize invoices by vendor, update Q1 summary, and flag any secrets.";

  const errEl = document.createElement("p");
  errEl.className = "dr-error";
  errEl.setAttribute("role", "alert");
  errEl.hidden = true;

  taskFieldWrap.append(taskLabel, textarea, errEl);

  const presets = document.createElement("div");
  presets.className = "task-presets";
  const presetItems = [
    "Organize receipts & PDFs by vendor",
    "Reconcile Q1 spreadsheet formulas",
    "Audit folder for secrets & prompt injections",
  ];
  for (const label of presetItems) {
    presets.appendChild(
      createButton({
        label,
        variant: "ghost",
        size: "sm",
        onClick: () => {
          textarea.value = label;
          errEl.hidden = true;
          textarea.removeAttribute("aria-invalid");
          textarea.focus();
        },
      })
    );
  }

  formBody.append(workspaceField.root, taskFieldWrap, presets);

  const startBtn = createButton({
    label: "Run in Shadow Workspace",
    variant: "primary",
    icon: "arrowRight",
    onClick: () => {
      const ws = workspaceField.input.value.trim();
      const prompt = textarea.value.trim();
      if (!ws || !prompt) {
        errEl.textContent =
          "Enter both an approved workspace folder and task instructions before starting.";
        errEl.hidden = false;
        textarea.setAttribute("aria-invalid", "true");
        return;
      }
      onStart({ workspace: ws, task: prompt });
    },
  });

  root.appendChild(
    createCard({
      title: "New Dryrun Transaction",
      subtitle: "All file reads are marked untrusted; commits require human confirmation.",
      body: formBody,
      actions: [startBtn],
    })
  );

  return root;
}
