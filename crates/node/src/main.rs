use clap::Parser;

fn main() -> std::process::ExitCode {
    let cli = oort_node::cli::Cli::parse();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build();
    let result = match runtime {
        Ok(rt) => {
            let result = rt.block_on(oort_node::cli::run(cli));
            // Drops what still runs, which kills the processes it started. A slow disk must not
            // hold up the exit.
            rt.shutdown_timeout(std::time::Duration::from_secs(1));
            result
        }
        Err(e) => Err(format!("cannot start: {e}")),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("oort-node: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
