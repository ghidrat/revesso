use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::check::{MAX_FILE, check, is_name};

/// The files of a skill by relative path, with `/` between folders.
pub type Text = BTreeMap<String, String>;

/// Where a skill applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Project,
    Everywhere,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub place: Place,
    /// The folders that hold its `SKILL.md`, one per kind of agent. There is always a first.
    pub folders: Vec<PathBuf>,
    /// Files besides text, such as scripts an agent could run.
    pub others: usize,
}

/// Folders the agents read, best known first. All but Claude Code read the first one.
const FOLDERS: [&str; 4] = [
    ".agents/skills",
    ".claude/skills",
    ".opencode/skills",
    ".kimi-code/skills",
];

/// Every skill the agents would see in `project`, one entry per name and place.
pub fn find(project: Option<&Path>) -> Vec<Skill> {
    find_in(project, std::env::home_dir().as_deref())
}

fn find_in(project: Option<&Path>, home: Option<&Path>) -> Vec<Skill> {
    let mut skills: Vec<Skill> = Vec::new();
    for (root, place) in [(project, Place::Project), (home, Place::Everywhere)] {
        let Some(root) = root else {
            continue;
        };
        for folder in FOLDERS {
            let Ok(entries) = fs::read_dir(root.join(folder)) else {
                continue;
            };
            for entry in entries.flatten() {
                let Some(skill) = inspect(&entry.path(), place) else {
                    continue;
                };
                let known = skills
                    .iter_mut()
                    .find(|known| known.place == place && known.name == skill.name);
                match known {
                    Some(known) => known.folders.extend(skill.folders),
                    None => skills.push(skill),
                }
            }
        }
    }
    skills.sort_by(|one, two| {
        (one.place != Place::Project, &one.name).cmp(&(two.place != Place::Project, &two.name))
    });
    skills
}

fn inspect(folder: &Path, place: Place) -> Option<Skill> {
    let text = read_text(&folder.join("SKILL.md")).ok()?;
    let fields = header(&text);
    let name = folder.file_name()?.to_string_lossy().into_owned();
    let mut others = 0;
    let _ = walk(folder, &mut |path| {
        others += usize::from(path.extension().is_none_or(|extension| extension != "md"));
        Ok(())
    });
    Some(Skill {
        name,
        description: fields.get("description").cloned().unwrap_or_default(),
        place,
        folders: vec![folder.to_path_buf()],
        others,
    })
}

/// The fields at the top of a `SKILL.md`. Only plain, quoted and folded values are understood,
/// which is all that a name and a description need.
pub(crate) fn header(text: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let Some((header, _)) = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---"))
    else {
        return fields;
    };
    let mut current: Option<String> = None;
    for line in header.lines() {
        if line.starts_with([' ', '\t']) {
            // A longer value goes on in the next, indented lines.
            if let Some(value) = current.as_ref().and_then(|key| fields.get_mut(key)) {
                let value: &mut String = value;
                if !value.is_empty() {
                    value.push(' ');
                }
                value.push_str(line.trim());
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            current = None;
            continue;
        };
        let value = value.trim();
        let value = match value {
            ">" | "|" | ">-" | "|-" | ">+" | "|+" => "",
            _ => value
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'')?.strip_suffix('\''))
                .unwrap_or(value),
        };
        current = Some(key.trim().to_string());
        fields.insert(key.trim().to_string(), value.to_string());
    }
    fields
}

/// Someone on GitHub. The number never changes hands, unlike the login.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Author {
    pub id: u64,
    pub login: String,
}

/// Reads `author: login#123` from the metadata of a `SKILL.md`.
pub fn author(text: &str) -> Option<Author> {
    let fields = header(text);
    let value = fields.get("metadata")?.split_once("author:")?.1;
    let (login, id) = value.split_whitespace().next()?.split_once('#')?;
    let plain = |char: char| char.is_ascii_alphanumeric() || char == '-';
    if login.is_empty() || login.len() > 39 || !login.chars().all(plain) {
        return None;
    }
    Some(Author {
        id: id.parse().ok()?,
        login: login.into(),
    })
}

/// The `SKILL.md` with `author` in its metadata, replacing any that was there.
pub fn sign(text: &str, author: &Author) -> Option<String> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let (head, body) = text.strip_prefix("---\n")?.split_once("\n---")?;
    let mut lines = Vec::new();
    let mut inside = false;
    for line in head.lines() {
        if !line.starts_with([' ', '\t']) {
            inside = line.starts_with("metadata:");
        }
        if !inside {
            lines.push(line);
        }
    }
    Some(format!(
        "---\n{}\nmetadata:\n  author: {}#{}\n---{body}",
        lines.join("\n"),
        author.login,
        author.id
    ))
}

fn read_text(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    fs::File::open(path)?
        .take(MAX_FILE as u64 + 1)
        .read_to_string(&mut text)?;
    match text.len() > MAX_FILE {
        true => Err(io::Error::other(format!(
            "{} passa de {} KB",
            path.display(),
            MAX_FILE / 1024
        ))),
        false => Ok(text),
    }
}

fn walk(folder: &Path, visit: &mut impl FnMut(&Path) -> io::Result<()>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            walk(&entry.path(), visit)?;
        } else {
            visit(&entry.path())?;
        }
    }
    Ok(())
}

/// Reads a skill from its folder. Fails on anything that is not a regular text file.
pub fn read(folder: &Path) -> io::Result<Text> {
    let mut text = Text::new();
    walk(folder, &mut |path| {
        let name = path
            .strip_prefix(folder)
            .unwrap_or(path)
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(io::Error::other(format!("{name} é um atalho")));
        }
        let content = read_text(path)
            .map_err(|error| io::Error::other(format!("{name} não é texto simples: {error}")))?;
        text.insert(name, content);
        Ok(())
    })?;
    Ok(text)
}

/// Puts a checked skill where the agents look. Claude Code reads only its own folder, so it
/// gets a copy with `for_claude`.
pub fn install(
    text: &Text,
    project: Option<&Path>,
    name: &str,
    for_claude: bool,
) -> io::Result<PathBuf> {
    if let Some(problem) = check(name, text).into_iter().next() {
        return Err(io::Error::other(problem.to_string()));
    }
    let root = base(project)?;
    let folders = &FOLDERS[..if for_claude { 2 } else { 1 }];
    let targets: Vec<_> = folders
        .iter()
        .map(|folder| root.join(folder).join(name))
        .collect();
    if let Some(taken) = targets.iter().find(|target| target.exists()) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} já existe", taken.display()),
        ));
    }
    for target in &targets {
        for (file, content) in text {
            let path = target.join(file);
            // The check allows only plain names; this keeps a gap in it from writing elsewhere.
            let plain = |part| matches!(part, Component::Normal(_));
            if !Path::new(file).components().all(plain) {
                return Err(io::Error::other(format!("caminho recusado: {file}")));
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, content)?;
        }
    }
    Ok(targets[0].clone())
}

fn base(project: Option<&Path>) -> io::Result<PathBuf> {
    project
        .map(Path::to_path_buf)
        .or_else(std::env::home_dir)
        .ok_or_else(|| io::Error::other("não achei a pasta do usuário"))
}

/// Starts a new skill and returns its `SKILL.md`.
pub fn create(project: Option<&Path>, name: &str) -> io::Result<PathBuf> {
    if !is_name(name) {
        return Err(io::Error::other(
            "use letras minúsculas sem acento, números e hífen",
        ));
    }
    let skills = base(project)?.join(FOLDERS[0]);
    fs::create_dir_all(&skills)?;
    let folder = skills.join(name);
    fs::create_dir(&folder)?;
    let path = folder.join("SKILL.md");
    fs::write(
        &path,
        format!(
            "---\nname: {name}\ndescription: Diga aqui quando o agente deve usar esta skill.\n\
             ---\n\n# {name}\n\nEscreva o passo a passo que o agente deve seguir.\n"
        ),
    )?;
    Ok(path)
}

/// Moves every copy of a skill out of the agents' reach, into `kept`, and returns where they are.
pub fn remove(skill: &Skill, kept: &Path) -> io::Result<PathBuf> {
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let target = kept.join(format!("{}-{time}", skill.name));
    fs::create_dir_all(&target)?;
    for (ix, folder) in skill.folders.iter().enumerate() {
        move_folder(folder, &target.join((ix + 1).to_string()))?;
    }
    Ok(target)
}

fn move_folder(from: &Path, to: &Path) -> io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Another drive: copy first, and only then let go of the original.
    walk(from, &mut |path| {
        let to = to.join(path.strip_prefix(from).unwrap_or(path));
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(path, to).map(drop)
    })?;
    fs::remove_dir_all(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str) -> Text {
        let text = format!("---\nname: {name}\ndescription: Serve para testar.\n---\n\nPasso 1.\n");
        Text::from([("SKILL.md".into(), text)])
    }

    #[test]
    fn installs_finds_and_removes() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = project.path();
        install(&skill("minha-skill"), Some(root), "minha-skill", true).unwrap();
        assert!(root.join(".claude/skills/minha-skill/SKILL.md").is_file());
        assert!(install(&skill("minha-skill"), Some(root), "minha-skill", false).is_err());

        let found = find_in(Some(root), Some(home.path()));
        assert_eq!(found.len(), 1, "as cópias contam uma vez");
        assert_eq!(found[0].description, "Serve para testar.");

        let kept = remove(&found[0], &home.path().join("guardadas")).unwrap();
        assert!(kept.join("1/SKILL.md").is_file());
        assert!(kept.join("2/SKILL.md").is_file());
        assert_eq!(find_in(Some(root), Some(home.path())), []);
    }

    #[test]
    fn a_new_skill_is_ready_to_edit_and_never_replaces_one() {
        let project = tempfile::tempdir().unwrap();
        let path = create(Some(project.path()), "nova").unwrap();
        assert!(header(&fs::read_to_string(path).unwrap()).contains_key("description"));
        assert!(create(Some(project.path()), "nova").is_err());
        assert!(create(Some(project.path()), "../fora").is_err());
    }

    #[test]
    fn signing_replaces_the_author_and_keeps_the_rest() {
        let author = |id, login: &str| Author {
            id,
            login: login.into(),
        };
        let text = &skill("a")["SKILL.md"];
        assert_eq!(super::author(text), None);
        let signed = sign(text, &author(7, "ana")).unwrap();
        let again = sign(&signed, &author(8, "bia-x")).unwrap();
        assert_eq!(super::author(&signed), Some(author(7, "ana")));
        assert_eq!(super::author(&again), Some(author(8, "bia-x")));
        assert_eq!(header(&again)["description"], "Serve para testar.");
        assert!(again.ends_with("Passo 1.\n"));
        assert_eq!(super::author("---\nmetadata:\n  author: a b#1\n---"), None);
    }

    #[test]
    fn reads_quoted_and_folded_fields() {
        let fields = header(
            "---\r\nname: \"a\"\r\ndescription: >\r\n  uma linha\r\n  e outra\r\nlicense: MIT\r\n---\r\n",
        );
        assert_eq!(fields["name"], "a");
        assert_eq!(fields["description"], "uma linha e outra");
        assert_eq!(fields["license"], "MIT");
        assert!(header("sem cabeçalho").is_empty());
    }
}
