//! LLM provider and model configuration resolved from environment and flags.

use std::env;

use dryrun_agent::AgentConfig;
use dryrun_llm::{ApiKey, LlmProvider, OpenAiConfig, OpenAiProvider};

use crate::cli::CliError;

pub const DEFAULT_MODEL: &str = "gpt-4o-mini";

/// Resolved provider and agent configuration for running a task.
pub struct ResolvedLlm {
    pub provider: Box<dyn LlmProvider + Send + Sync>,
    pub agent_config: AgentConfig,
}

/// Resolves an LLM provider and [`AgentConfig`] from environment variables.
///
/// Checks `DRYRUN_MODEL` / `OPENAI_MODEL`, `DRYRUN_BASE_URL` / `OPENAI_BASE_URL`,
/// and `OPENAI_API_KEY`.
pub fn resolve_provider_from_env(model_override: Option<&str>) -> Result<ResolvedLlm, CliError> {
    let model = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| non_empty_env("DRYRUN_MODEL"))
        .or_else(|| non_empty_env("OPENAI_MODEL"))
        .unwrap_or_else(|| DEFAULT_MODEL.to_owned());

    let base_url = non_empty_env("DRYRUN_BASE_URL").or_else(|| non_empty_env("OPENAI_BASE_URL"));
    let api_key_raw = non_empty_env("OPENAI_API_KEY");

    let config = match (api_key_raw, base_url) {
        (Some(key_str), maybe_url) => {
            let api_key = ApiKey::new(key_str).map_err(|e| {
                CliError::new(
                    format!("Invalid OPENAI_API_KEY: {e}."),
                    "Set a non-empty OPENAI_API_KEY or unset it when using a local DRYRUN_BASE_URL.",
                )
            })?;
            let mut cfg = OpenAiConfig::hosted(api_key);
            if let Some(url) = maybe_url {
                cfg = cfg.with_base_url(url);
            }
            cfg
        }
        (None, Some(url)) => OpenAiConfig::local(url),
        (None, None) => {
            return Err(CliError::new(
                "No LLM provider configured (OPENAI_API_KEY and DRYRUN_BASE_URL are unset).",
                "Set OPENAI_API_KEY for OpenAI, or set DRYRUN_BASE_URL for a local OpenAI-compatible server.",
            ));
        }
    };

    let provider = OpenAiProvider::new(config).map_err(|e| {
        CliError::new(
            format!("Failed to initialize LLM provider: {e}."),
            "Check OPENAI_API_KEY and DRYRUN_BASE_URL / OPENAI_BASE_URL.",
        )
    })?;

    Ok(ResolvedLlm {
        provider: Box::new(provider),
        agent_config: AgentConfig::new(model),
    })
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}
