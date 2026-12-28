/**
 * Fictional workspace & transaction fixtures for the Dryrun UI.
 * All names, amounts, and tokens are fictional test data.
 */

export const INITIAL_TRANSACTION = {
  id: "tx-1",
  workspace: "/Users/priya/Documents/Meadowbrook-Q1",
  task: "Organize invoices and receipts by vendor, reconcile Q1 expense sheet, and flag any risky edits.",
  state: "PREVIEW",
  headline: "4 files changed: 1 added, 2 modified, 1 renamed.",
  riskFlags: [
    {
      kind: "formulas-replaced",
      path: "budgets/Q1_2025_Expenses (Master).xlsx",
      reason:
        "Spreadsheet 'budgets/Q1_2025_Expenses (Master).xlsx' replaced 2 formula(s) with static values (Summary!B2, Summary!B4).",
    },
    {
      kind: "likely-secret",
      path: "config/vendor_api.env",
      reason:
        "Likely secret (API key token) added in 'config/vendor_api.env' at line 3. Value redacted.",
    },
  ],
  files: [
    {
      id: "f-1",
      action: "added",
      fileType: "text",
      path: "config/vendor_api.env",
      summary: "Added text file (94 bytes).",
      delta: "+3 lines",
      selected: false,
      conflict: false,
      sideBySide: {
        leftLabel: "Original (did not exist)",
        rightLabel: "Shadow (tx-1)",
        rows: [
          { oldNum: "", oldText: "", newNum: "1", newText: "VENDOR_ENV=staging", kind: "add" },
          { oldNum: "", oldText: "", newNum: "2", newText: "TIMEOUT_MS=5000", kind: "add" },
          {
            oldNum: "",
            oldText: "",
            newNum: "3",
            newText: "[REDACTED: likely secret]",
            kind: "add",
          },
        ],
      },
    },
    {
      id: "f-2",
      action: "modified",
      fileType: "text",
      path: "notes.txt",
      summary: "Modified text file (+2 added, -1 removed lines).",
      delta: "+2/-1",
      selected: true,
      conflict: false,
      sideBySide: {
        leftLabel: "Original",
        rightLabel: "Shadow (tx-1)",
        rows: [
          {
            oldNum: "1",
            oldText: "Meadowbrook Bakery - Weekly Ops Notes",
            newNum: "1",
            newText: "Meadowbrook Bakery - Weekly Ops Notes",
            kind: "ctx",
          },
          {
            oldNum: "2",
            oldText: "- Check Northwind Paper delivery on Thursday.",
            newNum: "2",
            newText: "- Northwind Paper delivery confirmed for Thursday 09:00.",
            kind: "mod",
          },
          {
            oldNum: "3",
            oldText: "- Reconcile Q1 expense sheet before Friday 5pm.",
            newNum: "3",
            newText: "- Reconcile Q1 expense sheet before Friday 5pm.",
            kind: "ctx",
          },
          {
            oldNum: "",
            oldText: "",
            newNum: "4",
            newText: "- Archived Jan'25 cafe receipt under receipts/.",
            kind: "add",
          },
        ],
      },
    },
    {
      id: "f-3",
      action: "modified",
      fileType: "xlsx",
      path: "budgets/Q1_2025_Expenses (Master).xlsx",
      summary: "Modified spreadsheet (1 sheet affected; 3 cells changed).",
      delta: "3 cells",
      selected: true,
      conflict: false,
      sheetDiffs: [
        {
          sheet: "Summary",
          cell: "B2",
          oldValue: "1035.5",
          oldFormula: "=SUM(Transactions!C2:C4)",
          newValue: "1095.5",
          newFormula: null,
          status: "Formula replaced",
        },
        {
          sheet: "Summary",
          cell: "B4",
          oldValue: "1129.7",
          oldFormula: "=SUM(B2:B3)",
          newValue: "1189.7",
          newFormula: null,
          status: "Formula replaced",
        },
        {
          sheet: "Transactions",
          cell: "C3",
          oldValue: "185.5",
          oldFormula: null,
          newValue: "245.5",
          newFormula: null,
          status: "Value updated",
        },
      ],
    },
    {
      id: "f-4",
      action: "renamed",
      fileType: "pdf",
      path: "café_receipt — Jan'25.pdf -> receipts/2025-01_cafe_receipt.pdf",
      summary: "Renamed PDF (1 page, identical content).",
      delta: "1.2 KB",
      selected: true,
      conflict: false,
      sideBySide: {
        leftLabel: "Original: café_receipt — Jan'25.pdf",
        rightLabel: "Shadow: receipts/2025-01_cafe_receipt.pdf",
        rows: [
          {
            oldNum: "1",
            oldText: "Cornerstone Cafe Receipt (1 page, identical bytes)",
            newNum: "1",
            newText: "Cornerstone Cafe Receipt (1 page, identical bytes)",
            kind: "ctx",
          },
        ],
      },
    },
  ],
};

export const INITIAL_HISTORY = [
  {
    id: "tx-1",
    state: "PREVIEW",
    workspace: "/Users/priya/Documents/Meadowbrook-Q1",
    summary: "4 files staged for Q1 invoice & expense cleanup",
    timestamp: "Today, 14:58",
    canUndo: false,
  },
  {
    id: "tx-0",
    state: "COMMITTED",
    workspace: "/Users/priya/Documents/Meadowbrook-Q1",
    summary: "Committed 2 file(s): archived Dec 2024 bank statement",
    timestamp: "Yesterday, 17:12",
    canUndo: true,
  },
];

export const PROGRESS_STEPS = [
  "Scanning workspace manifest (16 files, 10 PDFs, 1 XLSX)",
  "Isolating shadow workspace in .dryrun_stage",
  "Analyzing text, spreadsheet formulas, and PDFs",
  "Running risk & secret checks",
  "Preparing review card",
];
