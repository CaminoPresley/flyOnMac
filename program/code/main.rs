mod window;

use std::env;
use std::io::{self, IsTerminal, Write};
use std::process::{self, ExitCode};

use fly_on_mac::{
    Paths, Result, WAITS, ask_for_approval, check_mac, install, ready_message, start_game, status,
};

/// The licenses for all the code in this program. They're built in because
/// they have to come with every copy. Created by tools/licenses.sh.
const LICENSES: &[u8] = include_bytes!("../licenses.html");

/// The release's version, which tools/version.sh chooses. Builds outside GitHub
/// Actions use the one in Cargo.toml.
const VERSION: &str = match option_env!("FLYONMAC_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

const HELP: &str = "\
flyOnMac sets up the Windows version of Learn to Fly 3 in Steam on this Mac.

  flyOnMac             set up or repair the game, asking before any change
  flyOnMac --check     show what's set up, without changing anything
  flyOnMac --version   show this version's number
  flyOnMac --licenses  show the licenses of the code in this program";

fn main() -> ExitCode {
    if let Some(option) = env::args().nth(1) {
        return use_option(&option);
    }

    // The app and the Terminal version are the same program. Finder opens the
    // app without a terminal.
    let in_app = env::current_exe().is_ok_and(|exe| {
        exe.parent()
            .is_some_and(|folder| folder.ends_with("Contents/MacOS"))
    });
    if in_app && !io::stdin().is_terminal() {
        window::run(use_window);
    }
    use_terminal()
}

fn use_option(option: &str) -> ExitCode {
    let text = match option {
        "--check" => Paths::for_this_mac().map(|paths| status(&paths).into_bytes()),
        "--version" => Ok(VERSION.into()),
        "--licenses" => Ok(LICENSES.into()),
        "--help" | "-h" => Ok(HELP.into()),
        _ => Err(format!("There's no option {option:?}.\n\n{HELP}")),
    };
    let written = text.and_then(|mut text| {
        text.push(b'\n');
        io::stdout()
            .write_all(&text)
            .map_err(|error| error.to_string())
    });
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn use_terminal() -> ExitCode {
    println!("flyOnMac: Learn to Fly 3\n");

    let approve = |changes: &str| {
        let is_terminal = io::stdin().is_terminal();
        ask_for_approval(changes, is_terminal, &mut io::stdin().lock())
    };
    let result = Paths::for_this_mac().and_then(|paths| {
        install(&paths, &WAITS, approve)?;
        Ok(ready_message(&paths))
    });
    match result {
        Ok(message) => {
            println!("\nDone. {message}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("\nStopped: {error}");
            ExitCode::FAILURE
        }
    }
}

fn use_window() {
    while let Err(error) = install_in_window() {
        if !window::ask("Setup stopped", &error, "Close", "Try Again") {
            return;
        }
    }
}

fn install_in_window() -> Result<()> {
    let mut paths = Paths::for_this_mac()?;
    if let Err(reason) = check_mac(&paths) {
        // Trying again won't help, so this only has a Close button.
        window::tell("This Mac isn't supported", &one_line_each(&reason), "Close");
        return Ok(());
    }
    paths.window = Some(|message| window::show("Setting up Learn to Fly 3", message));
    install(&paths, &WAITS, |changes| {
        let text = format!(
            "Before you continue, setup will:\n\n{}\n\nThe README explains how to undo \
             this: https://github.com/CaminoPresley/flyOnMac#undo-it",
            one_line_each(changes)
        );
        if !window::ask(
            "Set up Learn to Fly 3?",
            &text,
            "Cancel",
            "Agree and Set Up",
        ) {
            process::exit(0);
        }
        Ok(())
    })?;

    let text = ready_message(&paths);
    if window::ask("Learn to Fly 3 is ready", &text, "Close", "Play Now") {
        start_game(&paths)?;
    }
    Ok(())
}

/// Removes Terminal's line breaks, because the window wraps long lines itself.
/// Keeps each paragraph and list item separate, with space between them.
fn one_line_each(text: &str) -> String {
    text.replace("\n- ", "\n\n- ")
        .split("\n\n")
        .map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n\n")
}
