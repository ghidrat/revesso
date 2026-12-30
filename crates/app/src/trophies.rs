//! Badges. Those for how someone works are counted here and never leave the machine, so they are
//! shown as what they are: a personal record. Those of the community come from the public shelf,
//! where anyone can check them.

use gpui_kit::component::WindowExt;
use gpui_kit::*;
use skills::Shelf;

use crate::preferences::Preferences;
use crate::stitch::pattern;

/// Something worth counting. All of them are about keeping the agent honest, none about volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deed {
    /// Took back only a part of what an agent did.
    Picked,
    /// Accepted changes that the project's own check had just passed on.
    Proven,
    /// Applied the result of a duel.
    Judged,
    /// Moved a conversation to another agent.
    Relayed,
    /// Wrote a skill.
    Taught,
}

impl Deed {
    pub fn id(self) -> &'static str {
        match self {
            Self::Picked => "picked",
            Self::Proven => "proven",
            Self::Judged => "judged",
            Self::Relayed => "relayed",
            Self::Taught => "taught",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Source {
    /// Counted on this machine.
    Here(Deed, u32),
    /// Skills on the public shelf.
    Published(usize),
    /// A profile on the public shelf.
    Listed,
}

#[derive(Clone, Copy, Debug)]
pub struct Badge {
    pub name: &'static str,
    /// How to get it.
    pub how: &'static str,
    /// Its drawing, in cross stitch.
    pub art: u64,
    pub source: Source,
}

pub const BADGES: [Badge; 10] = [
    Badge {
        name: "Pinça",
        how: "Desfaça só um trecho do que o agente fez",
        art: pattern([
            "#......#", "##....##", ".##..##.", "..#..#..", "..#..#..", "...##...", "...##...",
            "...##...",
        ]),
        source: Source::Here(Deed::Picked, 1),
    },
    Badge {
        name: "Pente fino",
        how: "Desfaça 25 trechos, um a um",
        art: pattern([
            "########", "########", "#.#.#.#.", "#.#.#.#.", "#.#.#.#.", "#.#.#.#.", "#.#.#.#.",
            "........",
        ]),
        source: Source::Here(Deed::Picked, 25),
    },
    Badge {
        name: "Com prova",
        how: "Aceite mudanças com o teste valendo",
        art: pattern([
            "........", ".......#", "......##", ".#...##.", ".##.##..", "..###...", "...#....",
            "........",
        ]),
        source: Source::Here(Deed::Proven, 1),
    },
    Badge {
        name: "São Tomé",
        how: "Aceite com o teste valendo 20 vezes",
        art: pattern([
            "........", "..####..", ".#....#.", "#..##..#", "#..##..#", ".#....#.", "..####..",
            "........",
        ]),
        source: Source::Here(Deed::Proven, 20),
    },
    Badge {
        name: "Juiz",
        how: "Decida um duelo entre dois agentes",
        art: pattern([
            "...##...", ".######.", ".#.##.#.", "##.##.##", "##.##.##", "...##...", "...##...",
            ".######.",
        ]),
        source: Source::Here(Deed::Judged, 1),
    },
    Badge {
        name: "Bastão",
        how: "Passe uma conversa para outro agente",
        art: pattern([
            ".....###", ".....###", "....###.", "...###..", "..###...", ".###....", "###.....",
            "###.....",
        ]),
        source: Source::Here(Deed::Relayed, 1),
    },
    Badge {
        name: "Mestre",
        how: "Escreva uma skill",
        art: pattern([
            "........", ".##..##.", "########", "#..##..#", "#..##..#", "#..##..#", "########",
            "...##...",
        ]),
        source: Source::Here(Deed::Taught, 1),
    },
    Badge {
        name: "Vizinho",
        how: "Publique seu perfil na comunidade",
        art: pattern([
            "...##...", "..####..", ".######.", "########", ".#....#.", ".#.##.#.", ".#.##.#.",
            ".######.",
        ]),
        source: Source::Listed,
    },
    Badge {
        name: "Na vitrine",
        how: "Publique uma skill",
        art: pattern([
            "########", "#.#.#.#.", ".#.#.#.#", "#......#", "#.####.#", "#.#..#.#", "#.####.#",
            "########",
        ]),
        source: Source::Published(1),
    },
    Badge {
        name: "Prateleira cheia",
        how: "Publique 5 skills",
        art: pattern([
            "#.##.#.#", "#.##.#.#", "#.##.#.#", "########", "##.#.##.", "##.#.##.", "##.#.##.",
            "########",
        ]),
        source: Source::Published(5),
    },
];

impl Badge {
    /// How far someone is, and how far they need to go.
    pub fn progress(&self, person: Option<u64>, shelf: Option<&Shelf>, cx: &App) -> (u32, u32) {
        let public = person.zip(shelf);
        match self.source {
            Source::Here(deed, needed) => (Preferences::read(cx).deeds(deed), needed),
            Source::Published(needed) => {
                let skills = public.map_or(0, |(id, shelf)| shelf.skills_by(id));
                (skills as u32, needed as u32)
            }
            Source::Listed => {
                let listed = public.is_some_and(|(id, shelf)| shelf.person(id).is_some());
                (listed.into(), 1)
            }
        }
    }

    /// Whether the shelf shows that `person` has it. Badges from other machines are not shown.
    pub fn is_public_for(&self, person: u64, shelf: &Shelf) -> bool {
        match self.source {
            Source::Here(..) => false,
            Source::Published(needed) => shelf.skills_by(person) >= needed,
            Source::Listed => shelf.person(person).is_some(),
        }
    }
}

/// Counts `deed` and tells the user if that was the one missing for a badge.
pub fn record(deed: Deed, window: &mut Window, cx: &mut App) {
    let mut count = 0;
    Preferences::update(cx, |preferences| count = preferences.add_deed(deed));
    let earned = |badge: &&Badge| match badge.source {
        Source::Here(known, needed) => known == deed && needed == count,
        _ => false,
    };
    if let Some(badge) = BADGES.iter().find(earned) {
        window.push_notification(format!("Nova badge: {}", badge.name), cx);
    }
}
