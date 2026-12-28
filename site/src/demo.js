const STAGES = [
  {
    id: "task",
    step: "01",
    label: "Stage (MCP)",
    badge: "RUNNING · tx-1",
    caption: "Your agent edits an isolated shadow copy via dryrun-mcp. Real files stay untouched.",
  },
  {
    id: "preview",
    step: "02",
    label: "Preview",
    badge: "PREVIEW · tx-1",
    caption: "Inspect text, spreadsheet, and PDF diffs alongside automatic risk flags.",
  },
  {
    id: "approve",
    step: "03",
    label: "Approve",
    badge: "COMMITTED · tx-1",
    caption: "Select the exact files to apply. Unchecked files stay out of your folder.",
  },
  {
    id: "undo",
    step: "04",
    label: "Undo",
    badge: "PREVIEW · tx-2",
    caption: "Undo creates an inverse transaction so you can preview the restore too.",
  },
];

function renderStageBody(stageId) {
  if (stageId === "task") {
    return `
      <div class="demo-panel-grid">
        <div class="demo-card">
          <div class="demo-card__label">Connected agent (dryrun-mcp)</div>
          <div class="demo-prompt">Your MCP client stages changes to receipts, notes.txt, and Q1_Expenses.xlsx without touching disk.</div>
          <div class="demo-meta-row">
            <span class="demo-pill demo-pill--accent">Shadow workspace: active</span>
            <span class="demo-pill">Real folder: untouched</span>
          </div>
        </div>
        <div class="demo-card">
          <div class="demo-card__label">MCP tool activity</div>
          <ul class="demo-steps">
            <li class="is-done">begin → opened transaction tx-1</li>
            <li class="is-done">rename → café_receipt.pdf → receipts/2025-01_cafe.pdf</li>
            <li class="is-done">write → updated notes.txt (+2/-1 lines)</li>
            <li class="is-active">preview → building review card and scanning for secrets…</li>
          </ul>
        </div>
      </div>
    `;
  }

  if (stageId === "preview") {
    return `
      <div class="demo-flags">
        <div class="demo-flag demo-flag--warn">
          <strong>[RISK: FORMULAS_REPLACED]</strong> Q1_Expenses.xlsx replaced 1 formula with a static value (Summary!B4).
        </div>
        <div class="demo-flag demo-flag--danger">
          <strong>[RISK: LIKELY_SECRET]</strong> Redacted API token in .env.local before rendering.
        </div>
      </div>
      <div class="demo-review-grid">
        <div class="demo-card">
          <div class="demo-card__label">Changes (Space to toggle)</div>
          <ul class="demo-files">
            <li class="is-selected">[x] <span class="tag-mod">[~]</span> notes.txt</li>
            <li class="is-selected">[x] <span class="tag-ren">[R]</span> receipts/2025-01_cafe.pdf</li>
            <li>[ ] <span class="tag-add">[+]</span> .env.local</li>
          </ul>
        </div>
        <div class="demo-card">
          <div class="demo-card__label">Diff · notes.txt</div>
          <pre class="demo-diff"><code>@@ -1,2 +1,3 @@
  Weekly Ops Notes
<span class="diff-del">- Check paper delivery Thursday</span>
<span class="diff-add">+ Paper delivery confirmed Thursday 09:00</span>
<span class="diff-add">+ Archived Jan receipt under receipts/</span></code></pre>
        </div>
      </div>
    `;
  }

  if (stageId === "approve") {
    return `
      <div class="demo-panel-grid">
        <div class="demo-card">
          <div class="demo-card__label">Partial commit</div>
          <div class="demo-result-title">Committed 2 file(s) from tx-1 · skipped 1 file(s)</div>
          <p class="demo-muted">Journaled commit verified workspace locks and checksums before writing.</p>
          <ul class="demo-files">
            <li class="is-selected"><span class="tag-add">[APPLIED]</span> notes.txt</li>
            <li class="is-selected"><span class="tag-add">[APPLIED]</span> receipts/2025-01_cafe.pdf</li>
            <li><span class="tag-mod">[SKIPPED]</span> .env.local (left in shadow only)</li>
          </ul>
        </div>
        <div class="demo-card">
          <div class="demo-card__label">Command equivalent</div>
          <pre class="demo-diff"><code>$ dryrun commit --tx tx-1 \\
  --only notes.txt \\
  --only receipts/2025-01_cafe.pdf \\
  --yes

[COMMITTED] tx-1 committed 2 file(s), skipped 1 file(s).</code></pre>
        </div>
      </div>
    `;
  }

  return `
    <div class="demo-panel-grid">
      <div class="demo-card">
        <div class="demo-card__label">Inverse undo transaction</div>
        <div class="demo-result-title">Created tx-2 to reverse tx-1</div>
        <p class="demo-muted">Restoring files is also staged in PREVIEW so nothing is overwritten blindly.</p>
        <ul class="demo-files">
          <li class="is-selected">[x] <span class="tag-mod">[~]</span> Restore original notes.txt</li>
          <li class="is-selected">[x] <span class="tag-ren">[R]</span> receipts/2025-01_cafe.pdf → café_receipt.pdf</li>
        </ul>
      </div>
      <div class="demo-card">
        <div class="demo-card__label">Command equivalent</div>
        <pre class="demo-diff"><code>$ dryrun undo tx-1
[OK] Created undo transaction tx-2 for tx-1.
$ dryrun commit --tx tx-2 --yes
[COMMITTED] tx-2 committed 2 file(s), skipped 0 file(s).</code></pre>
      </div>
    </div>
  `;
}

export function initDemo() {
  const root = document.getElementById("demo-widget");
  if (!root) return;

  const tabsEl = document.getElementById("demo-tabs");
  const badgeEl = document.getElementById("demo-badge");
  const captionEl = document.getElementById("demo-caption");
  const stageEl = document.getElementById("demo-stage");
  const toggleBtn = document.getElementById("demo-play-toggle");
  if (!tabsEl || !badgeEl || !captionEl || !stageEl || !toggleBtn) return;

  let index = 0;
  let paused = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  let timer = null;

  const render = () => {
    const stage = STAGES[index];
    badgeEl.textContent = stage.badge;
    captionEl.textContent = stage.caption;
    stageEl.innerHTML = renderStageBody(stage.id);
    toggleBtn.textContent = paused ? "Play" : "Pause";
    toggleBtn.setAttribute("aria-pressed", String(paused));

    for (const btn of tabsEl.querySelectorAll("[data-demo-index]")) {
      const idx = Number(btn.getAttribute("data-demo-index"));
      btn.setAttribute("aria-selected", String(idx === index));
    }
  };

  tabsEl.innerHTML = STAGES.map(
    (s, idx) =>
      `<button type="button" class="demo-tab" role="tab" data-demo-index="${idx}" aria-selected="${idx === 0}">
        <span class="demo-tab__step">${s.step}</span> ${s.label}
      </button>`
  ).join("");

  tabsEl.addEventListener("click", (event) => {
    const target = event.target.closest("[data-demo-index]");
    if (!target) return;
    index = Number(target.getAttribute("data-demo-index"));
    paused = true;
    render();
  });

  toggleBtn.addEventListener("click", () => {
    paused = !paused;
    render();
  });

  root.addEventListener("mouseenter", () => {
    if (timer !== null) {
      window.clearInterval(timer);
      timer = null;
    }
  });

  const startTimer = () => {
    if (timer !== null || paused) return;
    timer = window.setInterval(() => {
      if (!paused) {
        index = (index + 1) % STAGES.length;
        render();
      }
    }, 3600);
  };

  root.addEventListener("mouseleave", startTimer);

  render();
  startTimer();
}
