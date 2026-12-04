mod app;
mod db;
mod domain;
mod import;
mod market;
mod num;
mod ui;

use std::time::Duration;

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyEventKind};

use app::App;
use db::Db;
use market::Market;

const USAGE: &str = "finsh — track your B3 investments in the terminal

Usage: finsh [--db PATH]

Options:
  --db PATH     database file (default: $FINSH_DB or ~/.local/share/finsh/finsh.db)
  -h, --help    show this help
  -V, --version show the version

Press ? inside the app for key bindings.";

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mut db_path = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("finsh {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--db" => {
                db_path = Some(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--db needs a path"))?
                        .into(),
                )
            }
            other => anyhow::bail!("unknown argument {other:?}\n\n{USAGE}"),
        }
    }
    let db_path = match db_path {
        Some(p) => p,
        None => db::default_path()?,
    };

    // Open everything that can fail before taking over the terminal.
    let db = Db::open(&db_path)?;
    let mut app = App::new(db, db_path, Market::spawn())?;

    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &mut app);
    ratatui::restore();
    result
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    while app.running {
        terminal.draw(|f| ui::draw(f, app))?;
        if event::poll(Duration::from_millis(200))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            app.on_key(key);
        }
        app.tick();
    }
    Ok(())
}
