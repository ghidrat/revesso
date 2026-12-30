use crate::check::is_hidden;
use crate::skill::{Author, author, header};

/// What a person tells the community about themselves. It lives in the repository as one small
/// text file per person, signed like a skill.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub bio: String,
    /// The person's mark, a drawing of eight by eight stitches. Zero means none yet.
    pub mark: u64,
}

const MAX_NAME: usize = 40;
const MAX_BIO: usize = 160;

impl Profile {
    /// Why this profile cannot be published.
    pub fn problem(&self) -> Option<String> {
        let odd = |text: &str| {
            text.chars()
                .any(|char| is_hidden(char) || char.is_control() || char == '"')
        };
        if self.name.trim().is_empty() {
            Some("falta o nome".into())
        } else if self.name.chars().count() > MAX_NAME {
            Some(format!("nome com mais de {MAX_NAME} letras"))
        } else if self.bio.chars().count() > MAX_BIO {
            Some(format!("frase com mais de {MAX_BIO} letras"))
        } else if odd(&self.name) || odd(&self.bio) {
            Some("nome e frase não podem ter aspas nem letras invisíveis".into())
        } else {
            None
        }
    }

    pub fn to_text(&self, author: &Author) -> String {
        format!(
            "---\nname: \"{}\"\ndescription: \"{}\"\nmark: {:016x}\nmetadata:\n  author: {}#{}\n---\n",
            self.name.trim(),
            self.bio.trim(),
            self.mark,
            author.login,
            author.id
        )
    }

    pub fn parse(text: &str) -> Result<(Self, Author), String> {
        let fields = header(text);
        let field = |name| fields.get(name).cloned().unwrap_or_default();
        let author = author(text).ok_or("falta metadata com author: login#número")?;
        let profile = Self {
            name: field("name"),
            bio: field("description"),
            mark: u64::from_str_radix(&field("mark"), 16).unwrap_or_default(),
        };
        match profile.problem() {
            Some(problem) => Err(problem),
            None => Ok((profile, author)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_survives_the_trip() {
        let author = Author {
            id: 7,
            login: "ana".into(),
        };
        let profile = Profile {
            name: "Ana: a dev".into(),
            bio: "Faço jogos --- e café.".into(),
            mark: 0x8100_0000_0000_0081,
        };
        let text = profile.to_text(&author);
        assert_eq!(Profile::parse(&text), Ok((profile.clone(), author)));
        assert!(Profile::parse("---\nname: x\n---\n").is_err());
        let sneaky = Profile {
            name: "a\"\nmetadata:\n  author: outra#1".into(),
            ..profile
        };
        assert!(sneaky.problem().is_some());
    }
}
