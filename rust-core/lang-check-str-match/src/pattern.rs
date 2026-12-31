//! The patterns inside the string literals of `match_str!`.

use proc_macro2::Span;
use syn::{Ident, LitStr};

/// One string literal of an arm.
pub enum Pattern {
    /// `"block"`: the whole string.
    Exact(String),
    /// `"check[{inner}]"`: a prefix, a suffix after it, and what is between them.
    Around {
        prefix: String,
        suffix: String,
        /// `None` for `{_}`.
        name: Option<Ident>,
    },
}

/// A pattern read up to some point: the text before the capture, and the capture with the
/// text after it once there is one.
#[derive(Clone, Default)]
struct Partial {
    before: String,
    capture: Option<(Option<Ident>, String)>,
}

impl Partial {
    fn push(&mut self, text: &str) {
        self.capture
            .as_mut()
            .map_or(&mut self.before, |(_, suffix)| suffix)
            .push_str(text);
    }
}

impl From<Partial> for Pattern {
    fn from(Partial { before, capture }: Partial) -> Self {
        match capture {
            None => Self::Exact(before),
            Some((name, suffix)) => Self::Around {
                prefix: before,
                suffix,
                name,
            },
        }
    }
}

impl Pattern {
    /// The patterns a literal stands for, in the order they are tried.
    ///
    /// `{name}` or `{_}` is the capture, `{{` and `}}` are the braces themselves. Each `{?text}`
    /// doubles the patterns: with the text first, then without it.
    pub fn parse(literal: &LitStr) -> syn::Result<Vec<Self>> {
        let error = |message: &str| Err(syn::Error::new(literal.span(), message));
        let source = literal.value();
        let mut rest = source.chars().peekable();
        let mut variants = vec![Partial::default()];

        while let Some(c) = rest.next() {
            if !matches!(c, '{' | '}') || rest.next_if_eq(&c).is_some() {
                for variant in &mut variants {
                    variant.push(c.encode_utf8(&mut [0; 4]));
                }
                continue;
            }
            if c == '}' {
                return error("`}` without a `{` before it; write `}}` for the character");
            }
            let mut inside = String::new();
            loop {
                match rest.next() {
                    Some('}') => break,
                    Some(c) => inside.push(c),
                    None => return error("`{` without a `}`; write `{{` for the character"),
                }
            }
            if let Some(optional) = inside.strip_prefix('?') {
                if optional.is_empty() {
                    return error("`{?}` names no text that may be there");
                }
                variants = variants
                    .into_iter()
                    .flat_map(|without| {
                        let mut with = without.clone();
                        with.push(optional);
                        [with, without]
                    })
                    .collect();
            } else if variants[0].capture.is_some() {
                return error("a pattern takes one capture; write `{{` for the character");
            } else {
                let name = capture_name(&inside, literal.span())?;
                for variant in &mut variants {
                    variant.capture = Some((name.clone(), String::new()));
                }
            }
        }
        Ok(variants.into_iter().map(Self::from).collect())
    }

    pub const fn name(&self) -> Option<&Ident> {
        match self {
            Self::Exact(_) | Self::Around { name: None, .. } => None,
            Self::Around { name, .. } => name.as_ref(),
        }
    }

    /// Whether every string `other` matches is one that `self` matches too.
    pub fn covers(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Exact(this), Self::Exact(other)) => this == other,
            (Self::Exact(_), Self::Around { .. }) => false,
            (Self::Around { prefix, suffix, .. }, Self::Exact(other)) => other
                .strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.ends_with(suffix.as_str())),
            (
                Self::Around { prefix, suffix, .. },
                Self::Around {
                    prefix: other_prefix,
                    suffix: other_suffix,
                    ..
                },
            ) => {
                other_prefix.starts_with(prefix.as_str()) && other_suffix.ends_with(suffix.as_str())
            }
        }
    }
}

fn capture_name(name: &str, span: Span) -> syn::Result<Option<Ident>> {
    if name == "_" {
        return Ok(None);
    }
    let mut ident: Ident = syn::parse_str(name).map_err(|_| {
        syn::Error::new(
            span,
            format!("`{{{name}}}` is not a capture: it takes a variable name or `_`"),
        )
    })?;
    ident.set_span(span);
    Ok(Some(ident))
}
