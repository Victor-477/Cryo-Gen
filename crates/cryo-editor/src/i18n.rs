//! Interface language. English is the primary language; Portuguese is available as a secondary one.
//!
//! Every user-facing string goes through the [`tr!`] macro, which carries both versions:
//! `tr!("Scene saved: {}", "Cena salva: {}", path)`.
//!
//! What is written on the screen of a game is for its player, who may read another language than
//! whoever makes it: see [`in_game`].

use crate::texts::Table;
use std::cell::RefCell;
use std::rc::Rc;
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

thread_local!(static GAME: RefCell<Option<Rc<Table>>> = const { RefCell::new(None) });

/// Puts back what it was before.
#[must_use]
pub struct Until(Option<Rc<Table>>);

impl Drop for Until {
    fn drop(&mut self) {
        GAME.replace(self.0.take());
    }
}

/// From now until the end of what is returned, everything is written for the player of a game: in
/// their language, and with the game's translations.
pub fn in_game(table: &Rc<Table>) -> Until {
    Until(GAME.replace(Some(table.clone())))
}

/// The opposite: what goes to the Console from the middle of the drawing of a game.
pub fn in_editor() -> Until {
    Until(GAME.take())
}

/// A text of the game (a title, the name of an item), as the player reads it.
pub fn shown(text: &str) -> String {
    GAME.with_borrow(|g| g.as_ref().map_or_else(|| text.to_string(), |t| t.of(text)))
}

/// The engine's own texts have two languages; in others, the game's table may bring them.
pub fn finish(text: String) -> String {
    GAME.with_borrow(|g| match g {
        Some(t) => {
            let text = if t.foreign() { t.of(&text) } else { text };
            t.is_ready(&text);
            text
        }
        None => text,
    })
}

pub fn lang() -> Lang {
    if let Some(l) = GAME.with_borrow(|g| g.as_ref().filter(|t| !t.code.is_empty()).map(|t| t.lang())) {
        return l;
    }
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
            $crate::i18n::finish(format!($pt $(, $arg)*))
        } else {
            $crate::i18n::finish(format!($en $(, $arg)*))
        }
    };
}
