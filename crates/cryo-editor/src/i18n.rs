//! Interface language. English is the primary language; Portuguese is available as a secondary one.
//!
//! Every user-facing string goes through the [`tr!`] macro, which carries both versions:
//! `tr!("Scene saved: {}", "Cena salva: {}", path)`.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Pt,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Pt];

    /// Name of the language, written in that language.
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Pt => "Português",
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Pt => "pt",
        }
    }
    pub fn from_code(code: &str) -> Lang {
        if code.to_lowercase().starts_with("pt") {
            Lang::Pt
        } else {
            Lang::En
        }
    }
}

#[cfg(not(test))]
static LANG: AtomicU8 = AtomicU8::new(0);

#[cfg(not(test))]
fn with<R>(f: impl FnOnce(&AtomicU8) -> R) -> R {
    f(&LANG)
}

// tests run side by side, each with its language
#[cfg(test)]
fn with<R>(f: impl FnOnce(&AtomicU8) -> R) -> R {
    thread_local!(static LANG: AtomicU8 = const { AtomicU8::new(0) });
    LANG.with(f)
}

pub fn lang() -> Lang {
    if with(|l| l.load(Ordering::Relaxed)) == 1 {
        Lang::Pt
    } else {
        Lang::En
    }
}

pub fn set_lang(lang: Lang) {
    cryo_lang::set_portuguese(lang == Lang::Pt);
    with(|l| l.store(matches!(lang, Lang::Pt) as u8, Ordering::Relaxed));
}

/// The English or the Portuguese of a plain text.
pub fn pick(en: &str, pt: &str) -> String {
    if lang() == Lang::Pt { pt.to_string() } else { en.to_string() }
}

/// Picks the English or the Portuguese text (both are `format!`-style templates).
#[macro_export]
macro_rules! tr {
    ($en:literal, $pt:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::lang() == $crate::i18n::Lang::Pt {
            format!($pt $(, $arg)*)
        } else {
            format!($en $(, $arg)*)
        }
    };
}
