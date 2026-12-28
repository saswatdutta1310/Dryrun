use dryrun_api::{Error as ApiError, ReadView, RelPath, ShadowEngine, TxId};
use dryrun_llm::{ToolCall, ToolDefinition};
use serde::Deserialize;

use crate::security::wrap_untrusted_file;

/// Returns the strictly shadow-only tool definitions exposed to the agent.
///
/// No shell, network, or commit/undo tools are ever registered.
#[must_use]
pub fn shadow_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "shadow_list".to_owned(),
            description: "List all file paths visible in the current shadow transaction."
                .to_owned(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "shadow_read".to_owned(),
            description: "Read a file from the shadow transaction (or original base).".to_owned(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "view": { "type": "string", "enum": ["shadow", "original"] }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "shadow_write".to_owned(),
            description: "Write UTF-8 text contents to a path in the shadow workspace.".to_owned(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "contents": { "type": "string" }
                },
                "required": ["path", "contents"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "shadow_delete".to_owned(),
            description: "Delete a path in the shadow workspace (recorded as a whiteout)."
                .to_owned(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "shadow_rename".to_owned(),
            description: "Rename a path inside the shadow workspace.".to_owned(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string" },
                    "to": { "type": "string" }
                },
                "required": ["from", "to"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "shadow_changes".to_owned(),
            description: "List all staged shadow changes in the current transaction.".to_owned(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "shadow_checkpoint".to_owned(),
            description: "Create a checkpoint in the current shadow transaction.".to_owned(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
    ]
}

#[derive(Deserialize)]
struct ReadArgs {
    path: String,
    #[serde(default)]
    view: Option<String>,
}

#[derive(Deserialize)]
struct WriteArgs {
    path: String,
    contents: String,
}

#[derive(Deserialize)]
struct DeleteArgs {
    path: String,
}

#[derive(Deserialize)]
struct RenameArgs {
    from: String,
    to: String,
}

pub(crate) fn execute_shadow_tool(
    engine: &mut dyn ShadowEngine,
    tx: TxId,
    call: &ToolCall,
) -> String {
    match dispatch_tool(engine, tx, call) {
        Ok(output) => output,
        Err(err_msg) => serde_json::json!({ "error": err_msg }).to_string(),
    }
}

fn dispatch_tool(
    engine: &mut dyn ShadowEngine,
    tx: TxId,
    call: &ToolCall,
) -> Result<String, String> {
    match call.name.as_str() {
        "shadow_list" => {
            let paths = engine.list(tx).map_err(format_api_err)?;
            let list: Vec<&str> = paths.iter().map(RelPath::as_str).collect();
            Ok(serde_json::json!({ "paths": list }).to_string())
        }
        "shadow_read" => {
            let args: ReadArgs =
                serde_json::from_str(&call.arguments_json).map_err(|e| e.to_string())?;
            let rel = RelPath::new(args.path).map_err(format_api_err)?;
            let view = match args.view.as_deref() {
                None | Some("shadow") => ReadView::Shadow,
                Some("original") => ReadView::Original,
                Some(other) => return Err(format!("invalid read view `{other}`")),
            };
            let bytes = engine.read(tx, &rel, view).map_err(format_api_err)?;
            let text = String::from_utf8_lossy(&bytes);
            let wrapped = wrap_untrusted_file(&rel, &text);
            Ok(serde_json::json!({ "path": rel.as_str(), "content": wrapped }).to_string())
        }
        "shadow_write" => {
            let args: WriteArgs =
                serde_json::from_str(&call.arguments_json).map_err(|e| e.to_string())?;
            let rel = RelPath::new(args.path).map_err(format_api_err)?;
            engine
                .write(tx, &rel, args.contents.as_bytes())
                .map_err(format_api_err)?;
            Ok(serde_json::json!({ "ok": true, "path": rel.as_str() }).to_string())
        }
        "shadow_delete" => {
            let args: DeleteArgs =
                serde_json::from_str(&call.arguments_json).map_err(|e| e.to_string())?;
            let rel = RelPath::new(args.path).map_err(format_api_err)?;
            engine.delete(tx, &rel).map_err(format_api_err)?;
            Ok(serde_json::json!({ "ok": true, "deleted": rel.as_str() }).to_string())
        }
        "shadow_rename" => {
            let args: RenameArgs =
                serde_json::from_str(&call.arguments_json).map_err(|e| e.to_string())?;
            let from = RelPath::new(args.from).map_err(format_api_err)?;
            let to = RelPath::new(args.to).map_err(format_api_err)?;
            engine.rename(tx, &from, &to).map_err(format_api_err)?;
            Ok(
                serde_json::json!({ "ok": true, "from": from.as_str(), "to": to.as_str() })
                    .to_string(),
            )
        }
        "shadow_changes" => {
            let changes = engine.changes(tx).map_err(format_api_err)?;
            let labels: Vec<String> = changes.iter().map(|c| format!("{c:?}")).collect();
            Ok(serde_json::json!({ "changes": labels }).to_string())
        }
        "shadow_checkpoint" => {
            let cp = engine.checkpoint(tx).map_err(format_api_err)?;
            Ok(serde_json::json!({ "checkpoint": cp.to_string() }).to_string())
        }
        disallowed => Err(format!(
            "tool `{disallowed}` is not permitted; only shadow file tools are available"
        )),
    }
}

fn format_api_err(err: ApiError) -> String {
    err.to_string()
}
