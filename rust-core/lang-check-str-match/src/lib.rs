//! `match_str!`, a `match` on strings whose arms name a prefix, a suffix and what is between.
#![warn(clippy::pedantic, clippy::nursery)]

mod pattern;

use pattern::Pattern;
use proc_macro2::{Span, TokenStream, TokenTree};
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, Ident, LitStr, Token};

/// A `match` on a string, with patterns that take off a prefix and a suffix.
///
/// ```
/// # use lang_check_str_match::match_str;
/// fn language(directive: &str) -> Option<&str> {
///     match_str!(directive {
///         "{?@}lang:{lang}" | "language={lang}" if !lang.is_empty() => Some(lang),
///         _ => None,
///     })
/// }
/// assert_eq!(language("@lang:fr"), Some("fr"));
/// assert_eq!(language("lang:fr"), Some("fr"));
/// assert_eq!(language("language=fr"), Some("fr"));
/// assert_eq!(language("lang:"), None);
/// ```
///
/// - `"block"` matches the whole string, `"lang:{lang}"`, `"{stem}.txt"` and `"[{inner}]"` what is
///   around the capture. `{_}` captures nothing. `{{` and `}}` are the braces themselves.
/// - A capture is what `strip_prefix` and then `strip_suffix` leave, borrowed from the string
///   that is matched. It may be empty, and the prefix and suffix never overlap.
/// - `{?text}` is text that may be there: `"{?@}lang:{x}"` is short for
///   `"@lang:{x}" | "lang:{x}"`, so it is taken off when that leaves a match.
/// - Alternatives are tried left to right, and all bind the same name. As in `match`, a guard is
///   asked again for each alternative that fits.
/// - The last arm is `_`. An arm that an earlier one always takes is a compile error.
#[proc_macro]
pub fn match_str(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    syn::parse::<MatchStr>(input)
        .map_or_else(syn::Error::into_compile_error, |input| input.expand())
        .into()
}

struct MatchStr {
    scrutinee: Expr,
    arms: Vec<Arm>,
    fallback: Expr,
}

struct Arm {
    /// Never empty.
    alternatives: Vec<Pattern>,
    guard: Option<Expr>,
    body: Expr,
}

impl Parse for MatchStr {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let scrutinee = parse_scrutinee(input)?;
        let content;
        syn::braced!(content in input);

        let mut arms: Vec<Arm> = Vec::new();
        while !content.peek(Token![_]) {
            if content.is_empty() {
                return Err(content.error("the last arm has to be `_ => …`"));
            }
            let arm = Arm::parse(&content, &arms)?;
            arms.push(arm);
        }

        content.parse::<Token![_]>()?;
        if content.peek(Token![if]) {
            return Err(content.error("`_` takes no guard: it is what is left when no arm fits"));
        }
        let fallback = parse_body(&content)?;
        if !content.is_empty() {
            return Err(content.error("an arm after `_` is never reached"));
        }
        Ok(Self {
            scrutinee,
            arms,
            fallback,
        })
    }
}

/// Everything before the braces that hold the arms.
fn parse_scrutinee(input: ParseStream) -> syn::Result<Expr> {
    let mut tokens = TokenStream::new();
    while !input.peek(syn::token::Brace) {
        if input.is_empty() {
            return Err(input.error("expected `{ … }` with the arms"));
        }
        tokens.extend([input.parse::<TokenTree>()?]);
    }
    syn::parse2(tokens)
}

/// `=> body`, and the comma after it, which a body in braces does not need.
fn parse_body(input: ParseStream) -> syn::Result<Expr> {
    input.parse::<Token![=>]>()?;
    let body = Expr::parse_with_earlier_boundary_rule(input)?;
    let braced = matches!(
        body,
        Expr::Block(_)
            | Expr::If(_)
            | Expr::Match(_)
            | Expr::ForLoop(_)
            | Expr::While(_)
            | Expr::Loop(_)
            | Expr::Unsafe(_)
    );
    if !input.is_empty() && (!braced || input.peek(Token![,])) {
        input.parse::<Token![,]>()?;
    }
    Ok(body)
}

impl Arm {
    fn parse(input: ParseStream, earlier: &[Self]) -> syn::Result<Self> {
        let literals = Punctuated::<LitStr, Token![|]>::parse_separated_nonempty(input)?;
        let mut alternatives: Vec<Pattern> = Vec::new();
        for literal in &literals {
            let refuse = |message| Err(syn::Error::new(literal.span(), message));
            for pattern in Pattern::parse(literal)? {
                if let Some(first) = alternatives.first()
                    && first.name() != pattern.name()
                {
                    return refuse("every alternative of an arm has to capture the same name");
                }
                let mut taken = earlier
                    .iter()
                    .filter(|arm| arm.guard.is_none())
                    .flat_map(|arm| &arm.alternatives)
                    .chain(&alternatives);
                if taken.any(|before| before.covers(&pattern)) {
                    return refuse("never reached: a pattern before it matches everything it does");
                }
                alternatives.push(pattern);
            }
        }

        let guard = if input.peek(Token![if]) {
            input.parse::<Token![if]>()?;
            Some(input.parse()?)
        } else {
            None
        };
        Ok(Self {
            alternatives,
            guard,
            body: parse_body(input)?,
        })
    }

    /// An `Option` of the capture (of `()` without one), from the first alternative that fits.
    fn capture(&self, subject: &Ident) -> TokenStream {
        let guard = self.guard.as_ref().map(|guard| quote!(if #guard));
        self.alternatives.iter().rfold(
            quote!(::core::option::Option::None),
            |otherwise, pattern| {
                let attempt = pattern.attempt(subject);
                let binding = binding(pattern.name());
                let value = pattern
                    .name()
                    .map_or_else(|| quote!(()), |name| quote!(#name));
                quote! {
                    match #attempt {
                        ::core::option::Option::Some(#binding) #guard =>
                            ::core::option::Option::Some(#value),
                        _ => #otherwise,
                    }
                }
            },
        )
    }
}

impl Pattern {
    /// The `strip_*` calls that `self` stands for.
    fn attempt(&self, subject: &Ident) -> TokenStream {
        match self {
            Self::Exact(text) => quote!((#subject == #text).then_some(())),
            Self::Around { prefix, suffix, .. } => quote! {
                #subject
                    .strip_prefix(#prefix)
                    .and_then(|rest| rest.strip_suffix(#suffix))
            },
        }
    }
}

fn binding(name: Option<&Ident>) -> TokenStream {
    name.map_or_else(|| quote!(_), |name| quote!(#name))
}

/// `body` in braces, once: rustc warns about a second pair (`unused_braces`).
fn block(body: &Expr) -> TokenStream {
    match body {
        Expr::Block(block) if block.label.is_none() && block.attrs.is_empty() => quote!(#body),
        _ => quote!({ #body }),
    }
}

impl MatchStr {
    /// An `if let … else if let … else` chain.
    ///
    /// Not a labelled block: a `break` or `continue` in a body has to reach the caller's loop,
    /// and rustc refuses an unlabelled one inside a labelled block (E0695).
    fn expand(&self) -> TokenStream {
        // Not visible to the bodies, which are written at the call site.
        let subject = Ident::new("subject", Span::mixed_site());
        let Self {
            scrutinee,
            arms,
            fallback,
        } = self;
        let chain = arms.iter().rfold(block(fallback), |otherwise, arm| {
            let binding = binding(arm.alternatives[0].name());
            let capture = arm.capture(&subject);
            let body = block(&arm.body);
            quote! {
                { if let ::core::option::Option::Some(#binding) = #capture #body else #otherwise }
            }
        });
        // `match`, not `let`, keeps a temporary in the scrutinee alive for the arms.
        // The slice takes a `String` as well as a `&str`, and keeps the lifetime of the latter.
        quote! {
            match &(#scrutinee)[..] { #subject => #chain }
        }
    }
}

#[cfg(test)]
mod tests;
