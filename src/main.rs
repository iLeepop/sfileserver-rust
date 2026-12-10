mod io;
mod http;

use crate::http::Server;

#[async_std::main]
async fn main() {
    let port = std::env::var("PORT").unwrap_or_default();
    let port = if port.is_empty() {
        String::from("8989")
    } else {
        port
    };

    let root = std::env::var("ROOT").unwrap_or_default();
    let root = if root.is_empty() {
        String::from(".")
    } else {
        root
    };
    let serving = match io::set_root(&root) {
        Ok(path) => path,
        Err(e) => {
            eprintln!("invalid ROOT {root:?}: {e}");
            std::process::exit(1);
        }
    };

    let server = match Server::new(String::from("0.0.0.0"), port.clone()).await {
        Ok(server) => server,
        Err(e) => {
            eprintln!("cannot listen on 0.0.0.0:{port}: {e}");
            std::process::exit(1);
        }
    };
    println!("serving {}", serving.display());
    println!("open http://127.0.0.1:{}", port);
    server.run().await;
}
