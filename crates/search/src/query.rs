//! The query as typed: words that must all match, quoted phrases, and a last word that may still be
//! being typed.

use crate::fold::words;

/// The most terms of a query, and words of a term; the rest is ignored.
const TERMS_MAX: usize = 32;

/// One thing that must be found: a word, or words that follow each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Term {
    pub words: Vec<String>,
    /// The last word matches the start of a word.
    pub prefix: bool,
}

impl Term {
    fn of(text: &str) -> Option<Term> {
        let words: Vec<String> = words(text).into_iter().take(TERMS_MAX).map(|w| w.folded).collect();
        (!words.is_empty()).then_some(Term { words, prefix: false })
    }

    /// The text to look for in a stream of words (see `index::stream`).
    pub fn needle(&self) -> String {
        let mut out = format!(" {}", self.words.join(" "));
        if !self.prefix {
            out.push(' ');
        }
        out
    }
}

/// A parsed query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub(crate) terms: Vec<Term>,
}

impl Query {
    /// Never fails: text without a word gives a query that matches nothing.
    pub fn parse(text: &str) -> Query {
        let mut terms: Vec<Term> = Vec::new();
        let mut typing = false;
        for (i, part) in text.split('"').enumerate() {
            let quoted = i % 2 == 1;
            let found: Vec<Term> =
                if quoted { Term::of(part).into_iter().collect() } else { part.split_whitespace().take(TERMS_MAX).filter_map(Term::of).collect() };
            if !found.is_empty() {
                // A closed phrase is finished; the closing quote makes the part after it even.
                typing = !quoted || text.matches('"').count() % 2 == 1;
            } else if quoted {
                typing = false;
            }
            terms.extend(found);
            terms.truncate(TERMS_MAX);
        }
        if typing
            && !text.ends_with(char::is_whitespace)
            && !text.ends_with('"')
            && let Some(last) = terms.last_mut()
        {
            last.prefix = true;
        }
        Query { terms }
    }

    /// Whether there is no word to look for.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }
}
