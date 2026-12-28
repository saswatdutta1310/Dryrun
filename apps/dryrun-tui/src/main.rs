use std::env;
use std::io;
use std::path::PathBuf;
use std::process;

use dryrun_core::shadow::WorkspaceEngine;
use dryrun_core::{StoreConfig, default_data_dir};
use dryrun_tui::cli::write_help;
#[cfg(feature = "agent")]
use dryrun_tui::llm::resolve_provider_from_env;
use dryrun_tui::{CliError, OutputConfig, parse_web_args, run_with_io};
#[cfg(feature = "agent")]
use dryrun_tui::{parse_run_args, run_one_shot_task};

fn main() {
    let raw_args: Vec<String> = env::args().skip(1).collect();

    if raw_args.iter().any(|a| a == "-h" || a == "--help") {
        let _ = write_help(&mut io::stdout());
        return;
    }
    if raw_args.iter().any(|a| a == "-V" || a == "--version") {
        println!("dryrun {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let config = OutputConfig::from_args_and_env(&raw_args);

    let (root, data_dir, forwarded_args) = match extract_engine_flags(&raw_args) {
        Ok(parsed) => parsed,
        Err(err) => {
            let _ = err.write_to(&mut io::stderr(), &config);
            process::exit(1);
        }
    };

    let mut engine = match WorkspaceEngine::open(StoreConfig::new(data_dir), root.clone()) {
        Ok(engine) => engine,
        Err(err) => {
            let cli_err = CliError::from(err);
            let _ = cli_err.write_to(&mut io::stderr(), &config);
            process::exit(1);
        }
    };

    if forwarded_args.is_empty() {
        if let Err(err) = dryrun_tui::tui::run_tui(root, engine) {
            let _ = err.write_to(&mut io::stderr(), &config);
            process::exit(1);
        }
        return;
    }

    match parse_web_args(&forwarded_args) {
        Ok(Some(web_args)) => {
            if let Err(msg) =
                dryrun_web::serve_local_web(root, engine, web_args.port, web_args.open_browser)
            {
                let err = CliError::new(msg, "Check port availability and retry.");
                let _ = err.write_to(&mut io::stderr(), &config);
                process::exit(1);
            }
            return;
        }
        Ok(None) => {}
        Err(err) => {
            let _ = err.write_to(&mut io::stderr(), &config);
            process::exit(1);
        }
    }

    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();

    #[cfg(feature = "agent")]
    match parse_run_args(&forwarded_args, &config) {
        Ok(Some(run_args)) => {
            let resolved = match resolve_provider_from_env(run_args.model.as_deref()) {
                Ok(r) => r,
                Err(err) => {
                    let _ = err.write_to(&mut io::stderr(), &run_args.config);
                    process::exit(1);
                }
            };
            if let Err(err) = run_one_shot_task(
                &mut engine,
                resolved.provider.as_ref(),
                &resolved.agent_config,
                &run_args.task,
                &mut output,
                &run_args.config,
            ) {
                let _ = err.write_to(&mut io::stderr(), &run_args.config);
                process::exit(1);
            }
            return;
        }
        Ok(None) => {}
        Err(err) => {
            let _ = err.write_to(&mut io::stderr(), &config);
            process::exit(1);
        }
    }

    if let Err(err) = run_with_io(
        &forwarded_args,
        &mut engine,
        &mut input,
        &mut output,
        &config,
    ) {
        let _ = err.write_to(&mut io::stderr(), &config);
        process::exit(1);
    }
}

fn extract_engine_flags(args: &[String]) -> Result<(PathBuf, PathBuf, Vec<String>), CliError> {
    let mut root: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = None;
    let mut forwarded = Vec::with_capacity(args.len());

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--root" => {
                i += 1;
                let val = args.get(i).ok_or_else(|| {
                    CliError::new(
                        "Missing directory path after '--root'.",
                        "Pass a workspace path like '--root .'.",
                    )
                })?;
                root = Some(PathBuf::from(val));
            }
            "--data-dir" => {
                i += 1;
                let val = args.get(i).ok_or_else(|| {
                    CliError::new(
                        "Missing directory path after '--data-dir'.",
                        "Pass a state directory path like '--data-dir /tmp/dryrun-data'.",
                    )
                })?;
                data_dir = Some(PathBuf::from(val));
            }
            _ => forwarded.push(args[i].clone()),
        }
        i += 1;
    }

    let resolved_root = match root {
        Some(r) => r,
        None => env::current_dir().map_err(|e| {
            CliError::new(
                format!("Failed to determine current directory: {e}."),
                "Pass '--root <path>' explicitly.",
            )
        })?,
    };
    let resolved_data_dir = match data_dir {
        Some(d) => d,
        None => default_data_dir().map_err(CliError::from)?,
    };
    Ok((resolved_root, resolved_data_dir, forwarded))
}
