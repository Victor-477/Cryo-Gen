//! The language of 1.0, that every 1.x keeps: each program of `tests/frozen` goes on printing the
//! same. New programs may come, and lines at the end of the ones that are here; what is written
//! stays. `CRYO_FREEZE=1 cargo test -p cryo-lang --test frozen` writes what a new program prints.

use cryo_lang::{Instance, NullHost, Value};
use std::path::Path;

/// What a program prints: its `start`, then `update` until it logs "end" or 20 times, and why it
/// stopped if it did. (What an error says may get better; that it is one, and where, stays.)
fn printed(file: &Path) -> String {
    let name = file.file_name().unwrap().to_string_lossy().to_string();
    let dir = file.parent().unwrap();
    let mut read = |f: &str| std::fs::read_to_string(dir.join(f)).map(|t| t.replace('\r', "")).map_err(|e| e.to_string());
    let script = match cryo_lang::load(&name, &mut read) {
        Ok(s) => s,
        Err(e) => return format!("not a program: line {}\n", e.line),
    };
    let mut host = NullHost::new();
    let run = || {
        let mut it = Instance::new(script, &mut host)?;
        it.call_event("start", &[], &mut host)?;
        for _ in 0..20 {
            if host.logs.last().is_some_and(|l| l == "end") {
                break;
            }
            it.call_event("update", &[Value::Num(0.25)], &mut host)?;
        }
        Ok(())
    };
    let end: Result<(), cryo_lang::CryoError> = run();
    let mut out: String = host.logs.iter().map(|l| format!("{l}\n")).collect();
    if let Err(e) = end {
        out += &format!("stopped at line {}\n", e.line);
    }
    out
}

#[test]
fn programs_of_1_0_print_the_same() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frozen");
    let mut seen = 0;
    for f in std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|e| e == "cryo")) {
        let now = printed(&f);
        let list = f.with_extension("txt");
        if !list.exists() && std::env::var_os("CRYO_FREEZE").is_some() {
            std::fs::write(&list, &now).unwrap();
        }
        let then = std::fs::read_to_string(&list).unwrap_or_else(|_| panic!("{}: what it prints is not there (CRYO_FREEZE=1 writes it)", f.display())).replace('\r', "");
        for (n, (now, then)) in now.lines().zip(then.lines()).enumerate() {
            assert_eq!(now, then, "{}: line {} of what it prints", f.display(), n + 1);
        }
        assert_eq!(now.lines().count(), then.lines().count(), "{}: how many lines it prints", f.display());
        seen += 1;
    }
    assert!(seen >= 8, "{seen}");
}

/// A new word would take its name away from the variables of the scripts that exist. What comes
/// after 1.0 has to be a word only where a name could not be, or a function (a script's own
/// names win over the ones of the engine).
#[test]
fn the_words_of_the_language_are_these() {
    let words = "script prop var let on fn if else while for in return break continue true false nil and or not match goto state use";
    let mut then: Vec<&str> = words.split(' ').collect();
    let mut now = cryo_lang::lexer::KEYWORDS.to_vec();
    then.sort_unstable();
    now.sort_unstable();
    assert_eq!(now, then);
}
