use std::process::ExitCode;

use naoi_store::AppDirs;

fn usage() {
    eprintln!("usage: naoi-server run --stdio | version");
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["version"] | ["--version"] => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["run", "--stdio"] => {
            let dirs = match AppDirs::system() {
                Ok(d) => d,
                Err(err) => {
                    eprintln!("naoi-server: {err:#}");
                    return ExitCode::FAILURE;
                }
            };
            match naoi_remote::server::serve(std::io::stdin().lock(), std::io::stdout(), dirs) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("naoi-server: {err:#}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            usage();
            ExitCode::from(2)
        }
    }
}
