//! `comfy-coder` — Coder's process. comfy-bot calls it.
//! Git, the terminal and the approvals are not in this process.

use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // comfy-coder library <dir> <ask>: the pages a step with that ask is given
    if args.first().is_some_and(|a| a == "library") && args.len() >= 3 {
        let Some(lib) = comfy_coder::Library::load(std::path::Path::new(&args[1])) else {
            eprintln!("comfy-coder: no library in {}", args[1]);
            return ExitCode::from(1);
        };
        println!("{}", comfy_coder::library_note(&lib, &args[2..].join(" ")).unwrap_or_else(|| "(no pages)".into()));
        return ExitCode::SUCCESS;
    }
    let addr = std::env::var("CODER_LISTEN").unwrap_or_default();
    if let Err(error) = comfy_coder::serve(&addr).await {
        eprintln!("comfy-coder: {error}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
