//! Print the forms the shipped inflection rules generate for each word on stdin.
//!
//! For comparing the rules with a reference dictionary. One tab-separated line per
//! generated form: the word, the form, and whether Harper accepts each without us
//! (`1` or `0`), since a wrong form Harper accepts anyway is not ours to fix.
//!
//! ```sh
//! cargo run --release --example inflect-words -- chosen < words.txt > forms.tsv
//! ```

use std::io::{self, BufRead, Write};
use std::thread;

use harper_core::spell::{Dictionary as _, FstDictionary};
use lang_check::morphology::inflection::{Origin, expand};

fn main() -> anyhow::Result<()> {
    let origin = match std::env::args().nth(1).as_deref() {
        Some("bundled") => Origin::Bundled,
        Some("chosen") => Origin::Chosen,
        _ => anyhow::bail!("usage: inflect-words <bundled|chosen> < words.txt"),
    };
    let words: Vec<String> = io::stdin().lock().lines().collect::<Result<_, _>>()?;
    let jobs = thread::available_parallelism()?.get().min(8);
    let size = words.len().div_ceil(jobs).max(1);
    let parts = thread::scope(|scope| {
        let handles: Vec<_> = words
            .chunks(size)
            .map(|chunk| scope.spawn(move || table(chunk, origin)))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("a worker panicked"))
            .collect::<anyhow::Result<Vec<_>>>()
    })?;
    let mut out = io::stdout().lock();
    for part in parts {
        out.write_all(part.as_bytes())?;
    }
    Ok(())
}

/// One word at a time, since `expand` does not say which word a form came from.
fn table(words: &[String], origin: Origin) -> anyhow::Result<String> {
    let harper = FstDictionary::curated();
    let mut out = String::new();
    for word in words {
        let mut forms: Vec<String> = expand([word.as_str()], origin)?.into_iter().collect();
        forms.sort();
        let known = u8::from(harper.contains_word_str(word));
        for form in forms {
            let accepted = u8::from(harper.contains_word_str(&form));
            out.push_str(&format!("{word}\t{form}\t{known}\t{accepted}\n"));
        }
    }
    Ok(out)
}
