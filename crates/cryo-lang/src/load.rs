//! Reads a script together with the files it uses.

use crate::{parse, CryoError, Script};
use std::collections::HashMap;
use std::rc::Rc;

/// Reads a file of the project, from its path.
pub type ReadFile<'a> = &'a mut dyn FnMut(&str) -> Result<String, String>;

/// The path of a file of the project, written in one way only. It never leaves the project.
pub(crate) fn file_path(path: &str) -> Result<String, String> {
    let path = path.trim().replace('\\', "/");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || path.starts_with('/') || path.contains(':') || parts.contains(&"..") {
        return Err(tr!(
            "`{path}` is not a file of the project (write it from the project folder, as in `scripts/util.cryo`)",
            "`{path}` não é um arquivo do projeto (escreva a partir da pasta do projeto, como em `scripts/util.cryo`)"
        ));
    }
    Ok(parts.join("/"))
}

/// Reads a script and the files it uses, ready to run.
pub fn load(path: &str, read: ReadFile) -> Result<Rc<Script>, CryoError> {
    let text = read(path).map_err(|e| CryoError::new(0, tr!("could not read ({e})", "não foi possível ler ({e})")))?;
    load_text(path, &text, read)
}

/// The same, for a script whose text is already known (and may not be saved yet).
pub fn load_text(path: &str, text: &str, read: ReadFile) -> Result<Rc<Script>, CryoError> {
    let mut script = parse(text)?;
    let mut open = vec![file_path(path).unwrap_or_else(|_| path.to_string())];
    link(&mut script, &mut open, &mut HashMap::new(), read)?;
    script.program()?;
    Ok(Rc::new(script))
}

/// `open`: the files being read, each used by the one before.
fn link(script: &mut Script, open: &mut Vec<String>, known: &mut HashMap<String, Rc<Script>>, read: ReadFile) -> Result<(), CryoError> {
    for u in &mut script.uses {
        let path = &u.path;
        if open.contains(path) {
            return Err(CryoError::new(u.line, tr!("`{path}` ends up using itself", "`{path}` acaba usando a si mesmo")));
        }
        if let Some(s) = known.get(path) {
            u.script = Some(s.clone());
            continue;
        }
        let text = read(path).map_err(|e| CryoError::new(u.line, tr!("could not read `{path}` ({e})", "não foi possível ler `{path}` ({e})")))?;
        // (what is wrong in the other file is told with its name)
        let inside = |e: CryoError| CryoError { file: e.file.or_else(|| Some(Rc::from(u.path.as_str()))), ..e };
        let mut used = parse(&text).map_err(inside)?;
        open.push(path.clone());
        link(&mut used, open, known, read).map_err(inside)?;
        open.pop();
        let used = Rc::new(used);
        known.insert(path.clone(), used.clone());
        u.script = Some(used);
    }
    Ok(())
}
