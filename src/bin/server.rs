use csed::server::Server;
use std::error::Error;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:7878".to_owned())
        .parse()?;
    let (server, local_addr) = Server::bind(addr).await?;
    println!("csed-server listening on {local_addr}");
    server.run().await?;
    Ok(())
}
