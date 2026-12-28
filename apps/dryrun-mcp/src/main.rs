use std::env;
use std::path::PathBuf;
use std::process;

use dryrun_core::{StoreConfig, default_data_dir};
use dryrun_mcp::{ApprovedRoots, DryrunMcpServer};
use rmcp::ServiceExt;

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "dryrun-mcp — MCP stdio server for dryrun shadow workspaces\n\
             Usage: dryrun-mcp --root <folder> [--root <folder>...] [--data-dir <dir>]\n\
             Flags: --root <folder>, --data-dir <dir>, --help, --version"
        );
        return;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("dryrun-mcp {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let (roots, data_dir) = match parse_args(&args) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("dryrun-mcp: {msg}");
            eprintln!("Usage: dryrun-mcp --root <folder> [--root <folder>...] [--data-dir <dir>]");
            process::exit(2);
        }
    };

    let approved = match ApprovedRoots::new(roots) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("dryrun-mcp: {err}");
            process::exit(2);
        }
    };

    let server = DryrunMcpServer::new(approved, StoreConfig::new(data_dir));
    let running = match server.serve(rmcp::transport::stdio()).await {
        Ok(running) => running,
        Err(err) => {
            eprintln!("dryrun-mcp: failed to start stdio server: {err}");
            process::exit(1);
        }
    };

    if let Err(err) = running.waiting().await {
        eprintln!("dryrun-mcp: server exited with error: {err}");
        process::exit(1);
    }
}

fn parse_args(args: &[String]) -> Result<(Vec<PathBuf>, PathBuf), String> {
    let mut roots = Vec::new();
    let mut data_dir: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--root" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing path after --root".to_owned())?;
                roots.push(PathBuf::from(val));
            }
            "--data-dir" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing path after --data-dir".to_owned())?;
                data_dir = Some(PathBuf::from(val));
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown flag '{other}'"));
            }
            positional => roots.push(PathBuf::from(positional)),
        }
        i += 1;
    }

    let resolved_data_dir = match data_dir {
        Some(dir) => dir,
        None => default_data_dir().map_err(|e| e.to_string())?,
    };
    Ok((roots, resolved_data_dir))
}
