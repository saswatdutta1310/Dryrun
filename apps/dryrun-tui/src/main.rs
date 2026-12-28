use std::env;
use std::io;
use std::process;

use dryrun_tui::{InMemoryEngine, OutputConfig, run_with_io};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut engine = InMemoryEngine::new();
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let config = OutputConfig::from_args_and_env(&args);

    if let Err(err) = run_with_io(&args, &mut engine, &mut input, &mut output, &config) {
        let _ = err.write_to(&mut io::stderr(), &config);
        process::exit(1);
    }
}
