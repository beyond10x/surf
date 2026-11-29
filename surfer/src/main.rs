mod browser;
mod engine;
mod page;
mod start;
mod window;

use clap::Parser;
use std::{error::Error, path::PathBuf};

#[derive(Parser)]
#[command(about = "Browse the web in a native window using the Surf engine")]
struct Options {
    /// Address to open (by default, the local Surfer start page).
    #[arg(value_name = "URL")]
    url: Option<String>,

    /// Surf agent executable (otherwise use SURF_AGENT, an installed engine or PATH).
    #[arg(long, value_name = "PATH")]
    engine: Option<PathBuf>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = Options::parse();
    let start = start::StartServer::new()?;
    window::run(options.engine.as_deref(), options.url, start.url())
}
