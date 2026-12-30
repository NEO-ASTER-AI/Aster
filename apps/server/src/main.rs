use anyhow::{Context, Result, ensure};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_ansi(false).init();
    let path = std::env::args_os()
        .nth(1)
        .context("usage: aster-server <config.toml>")?;
    if path == "backup" || path == "restore" {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        ensure!(
            args.len() == 2,
            "usage: aster-server backup|restore <source.sqlite> <new-file.sqlite>"
        );
        return aster_storage::copy_database(args[0].as_ref(), args[1].as_ref(), path == "restore");
    }
    let config: aster_server::Config = toml::from_str(&std::fs::read_to_string(path)?)?;
    let token = std::env::var("ASTER_TOKEN").context("set ASTER_TOKEN")?;
    aster_server::listen(config, token).await
}
