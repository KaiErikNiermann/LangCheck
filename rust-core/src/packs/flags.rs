//! How a Hunspell dictionary writes the flags of its entries and affixes.

/// One flag, whichever way the file writes it.
pub(super) type Flag = u64;

#[derive(Debug, Clone, Copy, Default)]
enum Kind {
    #[default]
    Letter,
    TwoLetters,
    Number,
}

/// The `FLAG` and `AF` lines of an `.aff` file.
#[derive(Debug, Default)]
pub(super) struct FlagSyntax {
    kind: Kind,
    /// What the `AF` lines number, from 1: an entry then has the number and not the flags.
    aliases: Vec<String>,
}

impl FlagSyntax {
    pub(super) fn of(aff: &str) -> Self {
        let mut found = Self::default();
        let mut aliases = Vec::new();
        for line in aff.lines() {
            let mut fields = line.split_whitespace();
            match (fields.next(), fields.next()) {
                (Some("FLAG"), Some(kind)) if kind.eq_ignore_ascii_case("long") => {
                    found.kind = Kind::TwoLetters;
                }
                (Some("FLAG"), Some(kind)) if kind.eq_ignore_ascii_case("num") => {
                    found.kind = Kind::Number;
                }
                (Some("AF"), flags) => aliases.push(flags.unwrap_or_default().to_string()),
                _ => {}
            }
        }
        // The first `AF` line says how many there are.
        found.aliases = aliases.into_iter().skip(1).collect();
        found
    }

    /// The flags written as `text`, or `None` when it is not how this file writes them.
    pub(super) fn flags(&self, text: &str) -> Option<Vec<Flag>> {
        match self.kind {
            Kind::Letter => Some(text.chars().map(Flag::from).collect()),
            Kind::TwoLetters => {
                let letters: Vec<char> = text.chars().collect();
                let (pairs, rest) = letters.as_chunks::<2>();
                rest.is_empty().then(|| {
                    pairs
                        .iter()
                        .map(|two| (Flag::from(two[0]) << 32) | Flag::from(two[1]))
                        .collect()
                })
            }
            Kind::Number if text.is_empty() => Some(Vec::new()),
            Kind::Number => text.split(',').map(|n| n.trim().parse().ok()).collect(),
        }
    }

    /// The flags of an entry or a rule, which may be the number of an `AF` line.
    pub(super) fn of_entry(&self, text: &str) -> Option<Vec<Flag>> {
        if self.aliases.is_empty() || text.is_empty() {
            return self.flags(text);
        }
        let alias = text.parse::<usize>().ok()?.checked_sub(1)?;
        self.flags(self.aliases.get(alias)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_that_cannot_be_read_are_told_from_none() {
        let long = FlagSyntax::of("FLAG long\n");
        assert_eq!(long.flags("AaBb").map(|flags| flags.len()), Some(2));
        assert_eq!(long.flags("AaB"), None);
        let numbers = FlagSyntax::of("FLAG num\n");
        assert_eq!(numbers.flags("1,1001"), Some(vec![1, 1001]));
        assert_eq!(numbers.flags("1,x"), None);
        let aliased = FlagSyntax::of("AF 2\nAF S\nAF SD\n");
        assert_eq!(aliased.of_entry("2"), aliased.flags("SD"));
        assert_eq!(aliased.of_entry(""), Some(Vec::new()));
        assert_eq!(aliased.of_entry("0"), None);
        assert_eq!(aliased.of_entry("3"), None);
    }
}
