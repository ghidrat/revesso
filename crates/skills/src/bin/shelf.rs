//! Checks the public shelf. The project's workflows run it:
//!
//! - `shelf <folder> --output index.json` writes the shelf as one file.
//! - `shelf <folder> --before <folder> --author login#123` also requires every difference between
//!   the two to belong to that person.

use std::process::ExitCode;

use skills::Author;

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(problems) => {
            problems.iter().for_each(|problem| eprintln!("{problem}"));
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<String, Vec<String>> {
    let usage = || {
        let text = "uso: shelf <pasta> [--output arquivo | --before pasta --author login#número]";
        vec![text.to_string()]
    };
    let (folder, rest) = args.split_first().ok_or_else(usage)?;
    let shelf = skills::collect(folder.as_ref())?;
    match rest {
        [] => {}
        [flag, output] if flag == "--output" => {
            let text = serde_json::to_string(&shelf).map_err(|error| vec![error.to_string()])?;
            std::fs::write(output, text).map_err(|error| vec![format!("{output}: {error}")])?;
        }
        [flag, before, other, author] if flag == "--before" && other == "--author" => {
            let (login, id) = author.split_once('#').ok_or_else(usage)?;
            let author = Author {
                id: id.parse().map_err(|_| usage())?,
                login: login.into(),
            };
            let before = skills::collect(before.as_ref())?;
            let foreign = skills::foreign_changes(&before, &shelf, &author);
            if !foreign.is_empty() {
                let text =
                    |place| format!("{place}: é de outra pessoa ou não está assinado por {login}");
                return Err(foreign.into_iter().map(text).collect());
            }
        }
        _ => return Err(usage()),
    }
    Ok(format!(
        "{} skills, {} pessoas",
        shelf.skills.len(),
        shelf.people.len()
    ))
}
