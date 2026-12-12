mod cli;
mod http;
mod io;

use crate::http::{Server, Ui};

#[async_std::main]
async fn main() {
    let options = match cli::parse(std::env::args_os().skip(1)) {
        Ok(cli::Outcome::Run(options)) => options,
        Ok(cli::Outcome::Help) => {
            print!("{}", cli::help());
            return;
        }
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!();
            eprintln!("Try 'sfileserver --help' for more information.");
            std::process::exit(2);
        }
    };

    // Precedence: command line > environment variable > default.
    let ui = if options.simple {
        Ui::Simple
    } else {
        Ui::Styled
    };
    let verbose = options.verbose;
    let directory = options
        .directory
        .or_else(|| env_non_empty("ROOT"))
        .unwrap_or_else(|| cli::DEFAULT_DIRECTORY.to_string());

    let port = match options.port {
        Some(port) => port,
        None => match env_non_empty("PORT") {
            Some(raw) => match cli::parse_port(&raw) {
                Ok(port) => port,
                Err(reason) => {
                    eprintln!("invalid PORT {raw:?}: {reason}");
                    std::process::exit(1);
                }
            },
            None => cli::DEFAULT_PORT,
        },
    };

    let serving = match io::set_root(&directory) {
        Ok(path) => path,
        Err(e) => {
            eprintln!("invalid directory {directory:?}: {e}");
            std::process::exit(1);
        }
    };

    let server = match Server::new(String::from("0.0.0.0"), port, verbose, ui).await {
        Ok(server) => server,
        Err(e) => {
            eprintln!("cannot listen on 0.0.0.0:{port}: {e}");
            std::process::exit(1);
        }
    };

    println!("serving {}", serving.display());
    println!("open http://127.0.0.1:{port}");
    server.run().await;
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}
