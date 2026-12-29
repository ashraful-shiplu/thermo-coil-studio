//! Reading a saved rating back from a file.
//!
//! A rating names its models, correlations and notes with static text. Read
//! from a file, each distinct text is kept once for the life of the program,
//! so opening a project many times does not grow the memory.

use std::{
    collections::HashSet,
    sync::{Mutex, OnceLock, PoisonError},
};

use serde::{Deserialize, Deserializer};

/// Static text that reads from a file. Written as an alias, serde does not
/// try to borrow it from the input.
pub type Text = &'static str;

static TEXTS: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();

/// The static text equal to `text`.
pub fn intern(text: String) -> &'static str {
    let mut known = TEXTS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(&kept) = known.get(text.as_str()) {
        return kept;
    }
    let kept: &'static str = Box::leak(text.into_boxed_str());
    known.insert(kept);
    kept
}

pub fn text<'de, D: Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    String::deserialize(d).map(intern)
}

pub fn texts<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<&'static str>, D::Error> {
    Ok(Vec::<String>::deserialize(d)?
        .into_iter()
        .map(intern)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_equal_texts_are_kept_once() {
        let a = intern("Wang et al. (2000)".to_owned());
        let b = intern("Wang et al. (2000)".to_owned());
        assert!(std::ptr::eq(a, b));
        assert_ne!(intern("other".to_owned()), a);
    }
}
