use std::io::Write;
use std::process::ExitCode;

use leopold::commands::{self, New};
use leopold::guide;
use leopold::tracker::List;
use leopold::ui::Server;

const USE: &str = "\
Use: leopold add                               answer a few questions, and it does the rest
     leopold <project> <version>               build the graph of a release
     leopold new <project> <code> [<docs>]     start a project from the addresses of its repositories
     leopold publish <project> [<owner/name>]  send the project to its public repository
     leopold issues [<project>]                list the issues that ask for an update
     leopold update <project> [<version>]      build, publish and close the issues
     leopold ui                                open the page that keeps track of imports

A project is a name such as laravel, which works from any folder, or a path or an https:// address.
A new project goes in ~/graphs, unless you give a path such as ./laravel.
Options of new: --path, --tag, --docs-path, --branch";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["ui"] => show(),
        ["add"] => guide::add(&mut std::io::stdin().lock()),
        ["new", place, ref rest @ ..] if !place.starts_with('-') => {
            New::read(rest).and_then(|new| commands::new(place, &new))
        }
        ["publish", place] => commands::open(place).and_then(|p| commands::publish(&p, None)),
        ["publish", place, slug] => {
            commands::open(place).and_then(|p| commands::publish(&p, Some(slug)))
        }
        ["issues"] => commands::issues(None),
        ["issues", place] => commands::open(place).and_then(|p| commands::issues(Some(&p))),
        ["update", place] => commands::open(place).and_then(|p| commands::update(&p, None)),
        ["update", place, version] => {
            commands::open(place).and_then(|p| commands::update(&p, Some(version)))
        }
        ["ui" | "add" | "new" | "publish" | "issues" | "update", ..] => return help(),
        [place, version] => {
            commands::open(place).and_then(|p| commands::import(&p, version).map(drop))
        }
        _ => return help(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn help() -> ExitCode {
    eprintln!("{USE}");
    ExitCode::from(2)
}

fn show() -> Result<(), String> {
    let server = Server::open(List::open()?)?;
    println!(
        "The import tracker is at {}\nPress Ctrl+C to stop it.",
        server.address()
    );
    let _ = std::io::stdout().flush();
    server.run();
    Ok(())
}
