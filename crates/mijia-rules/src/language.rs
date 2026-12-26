//! Localize messages at their source. Device names, rule contents and wire keys
//! are data, so they never pass through a string replacement filter.
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Language {
    #[default]
    Chinese,
    English,
}

// Each server process has one language. Embedded consumers and tests that do
// not initialize a locale retain the original Chinese contract.
static LANGUAGE: OnceLock<Language> = OnceLock::new();

pub fn initialize(language: Language) {
    let _ = LANGUAGE.set(language);
}

pub fn current() -> Language {
    LANGUAGE.get().copied().unwrap_or_default()
}

pub fn msg<'a>(zh: &'a str, en: &'a str) -> &'a str {
    match current() {
        Language::Chinese => zh,
        Language::English => en,
    }
}

/// Type-check both translations without evaluating formatting arguments twice.
#[macro_export]
macro_rules! localized_format {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        match $crate::language::current() {
            $crate::language::Language::Chinese => format!($zh $(, $arg)*),
            $crate::language::Language::English => format!($en $(, $arg)*),
        }
    };
}
