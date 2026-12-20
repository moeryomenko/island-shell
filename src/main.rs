mod config;
mod demo;
mod geometry;
mod launcher;
mod model;
mod render;
mod services;
mod view;
mod wayland;

use anyhow::{Result, ensure};
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long, conflicts_with_all = ["demo", "fixture_wayland"])]
    check_config: bool,
    /// Print negotiated capabilities while running.
    #[arg(long)]
    diagnostics: bool,
    /// Open the application launcher.
    #[arg(long, conflicts_with = "check_config")]
    launcher: bool,
    /// Open the launcher directly in the application grid.
    #[arg(long, requires = "launcher")]
    browse: bool,
    /// Enter search text in the launcher fixture.
    #[arg(long, requires_all = ["launcher", "demo"])]
    query: Option<String>,
    /// Render deterministic fixtures offscreen.
    #[arg(long, conflicts_with = "fixture_wayland")]
    demo: bool,
    /// Open a layer surface using fake providers and isolated commands.
    #[arg(long)]
    fixture_wayland: bool,
    #[command(flatten)]
    demo_options: demo::Options,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let config = config::Config::load(args.config.as_deref())?;
    if args.check_config {
        println!("Configuration is valid");
        return Ok(());
    }
    if args.demo {
        if args.launcher {
            return demo::launcher(
                config,
                args.demo_options,
                args.query.as_deref(),
                args.browse,
            );
        }
        return demo::run(config, args.demo_options);
    }
    ensure!(
        !rustix::process::geteuid().is_root(),
        "launch Island Shell as the Wayland session user"
    );
    wayland::run(
        config,
        wayland::Options {
            diagnostics: args.diagnostics,
            fixtures: args.fixture_wayland,
            launcher: args.launcher,
            browse: args.browse,
        },
    )
}
