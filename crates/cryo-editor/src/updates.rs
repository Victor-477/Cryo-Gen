//! New versions of the engine: once a day the editor reads the list of releases on GitHub, and
//! says when there is a newer one. Nothing is sent, and the games never do it.

use crate::app::State;
use eframe::egui::{self, RichText};
use std::cmp::Ordering;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

const LIST: &str = "https://api.github.com/repos/Victor-477/Cryo-Gen/releases?per_page=30";
const PAGE: &str = "https://github.com/Victor-477/Cryo-Gen/releases";
const DAY: u64 = 24 * 60 * 60;

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// `1.2.3` or `1.2.3-beta.4`: a version with something after the numbers comes before the one
/// without it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Version {
    numbers: [u32; 3],
    before: Vec<String>,
}

impl Version {
    fn read(tag: &str) -> Option<Version> {
        let tag = tag.strip_prefix('v').unwrap_or(tag);
        let (numbers, before) = tag.split_once('-').unwrap_or((tag, ""));
        let number = |n: &str| (n == "0" || !n.starts_with('0')).then(|| n.parse().ok())?;
        let numbers: Vec<u32> = numbers.split('.').map(number).collect::<Option<_>>()?;
        Some(Version { numbers: numbers.try_into().ok()?, before: before.split('.').filter(|p| !p.is_empty()).map(str::to_string).collect() })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        let part = |a: &String, b: &String| match (a.parse::<u32>(), b.parse::<u32>()) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            (Ok(_), _) => Ordering::Less,
            (_, Ok(_)) => Ordering::Greater,
            _ => a.cmp(b),
        };
        let names = || self.before.iter().zip(&other.before).map(|(a, b)| part(a, b)).find(|o| o.is_ne());
        self.numbers
            .cmp(&other.numbers)
            .then(self.before.is_empty().cmp(&other.before.is_empty()))
            .then_with(|| names().unwrap_or(self.before.len().cmp(&other.before.len())))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub page: String,
    /// What is new, in the simple Markdown of the release notes.
    pub notes: String,
}

/// The newest of the releases in GitHub's list, if it comes after `mine`. Who has a finished
/// version is not told about the ones being tested.
fn newest(list: &str, mine: &str) -> Result<Option<Release>, String> {
    let list: serde_json::Value = serde_json::from_str(list).map_err(|e| e.to_string())?;
    let list = list.as_array().ok_or_else(|| tr!("the answer is not a list of versions", "a resposta não é uma lista de versões"))?;
    let Some(mine) = Version::read(mine) else { return Ok(None) };
    let text = |r: &serde_json::Value, name: &str| r[name].as_str().unwrap_or("").to_string();
    let newest = list
        .iter()
        .filter(|r| r["draft"] != true)
        .filter_map(|r| Some((Version::read(&text(r, "tag_name"))?, r)))
        .filter(|(v, r)| !mine.before.is_empty() || (v.before.is_empty() && r["prerelease"] != true))
        .max_by(|a, b| a.0.cmp(&b.0));
    Ok(newest.filter(|(v, _)| *v > mine).map(|(_, r)| {
        // (only pages of the engine are opened, whatever the answer says)
        let page = Some(text(r, "html_url")).filter(|p| p.starts_with(&format!("{PAGE}/"))).unwrap_or(PAGE.into());
        Release { version: text(r, "tag_name").trim_start_matches('v').to_string(), page, notes: text(r, "body") }
    }))
}

/// Reads a page with the program for it that comes with every system (Windows since 2018).
fn fetch(url: &str) -> Result<String, String> {
    if cfg!(test) {
        return Err(String::new()); // (they stay offline)
    }
    let curl = match std::env::var_os("SystemRoot") {
        Some(windows) if cfg!(windows) => std::path::Path::new(&windows).join("System32").join("curl.exe"),
        _ => "curl".into(),
    };
    let mut ask = std::process::Command::new(curl);
    ask.args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--max-time", "20", "--max-filesize", "8000000"]);
    ask.args(["--user-agent", "CryoEngine", "--header", "Accept: application/vnd.github+json", url]);
    #[cfg(windows)]
    {
        // without a black window for a moment
        use std::os::windows::process::CommandExt;
        ask.creation_flags(0x0800_0000);
    }
    let answer = ask.stdin(std::process::Stdio::null()).output().map_err(|e| format!("curl: {e}"))?;
    if !answer.status.success() {
        return Err(String::from_utf8_lossy(&answer.stderr).trim().to_string());
    }
    String::from_utf8(answer.stdout).map_err(|e| e.to_string())
}

/// What the editor knows about new versions.
#[derive(Default)]
pub struct Updates {
    /// The answer that is on its way, and whether somebody asked for it (Help > Look for updates).
    coming: Option<(Receiver<Result<Option<Release>, String>>, bool)>,
    /// The last answer.
    pub found: Option<Result<Option<Release>, String>>,
    pub open: bool,
}

impl Updates {
    pub fn looking(&self) -> bool {
        self.coming.is_some()
    }

    fn look(&mut self, ctx: &egui::Context, asked: bool) {
        let (send, coming) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            send.send(fetch(LIST).and_then(|list| newest(&list, current()))).ok();
            ctx.request_repaint();
        });
        self.coming = Some((coming, asked));
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl State {
    /// Looks for a new version once a day, when nobody turned that off.
    pub fn look_for_updates(&mut self, ctx: &egui::Context) {
        let last = self.settings.updates_looked;
        // (a clock that went back does not stop it for years)
        let due = now().abs_diff(last) > DAY;
        let wanted = self.settings.updates.unwrap_or(true) && std::env::var_os("CRYO_NO_UPDATES").is_none();
        if due && wanted && !self.game_only && !cfg!(test) {
            self.ask_for_updates(ctx, false);
        }
    }

    pub fn ask_for_updates(&mut self, ctx: &egui::Context, asked: bool) {
        self.updates.open |= asked;
        if self.updates.looking() {
            return;
        }
        self.settings.updates_looked = now();
        self.settings.save();
        self.updates.look(ctx, asked);
    }

    fn take_updates(&mut self) {
        let Some((coming, asked)) = &self.updates.coming else { return };
        let answer = match coming.try_recv() {
            Ok(a) => a,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(String::new()),
        };
        // without a network nobody is bothered, unless they asked
        if answer.is_ok() || *asked {
            self.updates.found = Some(answer);
        }
        self.updates.coming = None;
    }

    /// The new version to tell about in the menu bar.
    pub fn new_version(&self) -> Option<&Release> {
        let Some(Ok(Some(r))) = &self.updates.found else { return None };
        (r.version != self.settings.update_skipped).then_some(r)
    }

    pub fn updates_ui(&mut self, ctx: &egui::Context) {
        self.take_updates();
        if !self.updates.open {
            return;
        }
        let mut open = true;
        let mut skip = None;
        egui::Window::new(tr!("Versions", "Versões")).open(&mut open).collapsible(false).resizable(true).default_width(520.0).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.label(tr!("This is version {}.", "Esta é a versão {}.", current()));
            ui.add_space(6.0);
            match &self.updates.found {
                _ if self.updates.looking() => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr!("Looking for a new version…", "Procurando uma versão nova…"));
                    });
                }
                Some(Ok(Some(r))) => {
                    ui.label(RichText::new(tr!("Cryo Engine {} is out", "Saiu a Cryo Engine {}", r.version)).heading());
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| notes(ui, &r.notes));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new(tr!("Open the download page", "Abrir a página de download")).strong()).on_hover_text(&r.page).clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(&r.page));
                        }
                        if ui.button(tr!("Skip this version", "Pular esta versão")).on_hover_text(tr!("The menu bar only tells about the next one", "A barra de menus só avisa da próxima")).clicked() {
                            skip = Some(r.version.clone());
                        }
                    });
                }
                Some(Ok(None)) => {
                    ui.label(tr!("It is the newest one.", "É a mais nova."));
                }
                Some(Err(e)) => {
                    ui.label(tr!("The list of versions could not be read.", "Não foi possível ler a lista de versões.")).on_hover_text(e);
                    ui.hyperlink_to(tr!("See it in the browser", "Ver no navegador"), PAGE);
                }
                None => {
                    if ui.button(tr!("Look for a new version", "Procurar uma versão nova")).clicked() {
                        skip = Some(String::new());
                    }
                }
            }
            ui.separator();
            let mut daily = self.settings.updates.unwrap_or(true);
            let hint = tr!("Reads the list of versions on GitHub. Nothing about you or your projects is sent.", "Lê a lista de versões no GitHub. Nada sobre você ou seus projetos é enviado.");
            if ui.checkbox(&mut daily, tr!("Look for new versions once a day", "Procurar versões novas uma vez por dia")).on_hover_text(hint).changed() {
                self.settings.updates = Some(daily);
                self.settings.save();
            }
        });
        match skip {
            Some(v) if v.is_empty() => self.ask_for_updates(ctx, true),
            Some(v) => {
                self.settings.update_skipped = v;
                self.settings.save();
                open = false;
            }
            None => {}
        }
        self.updates.open = open;
    }
}

/// What is new, from the release notes: the part after "New in", without the marks.
fn notes(ui: &mut egui::Ui, text: &str) {
    for (kind, line) in lines(text) {
        match kind {
            Line::Title => {
                ui.add_space(4.0);
                ui.label(RichText::new(line).strong());
            }
            Line::Item => {
                ui.horizontal_wrapped(|ui| ui.label(format!("• {line}")));
            }
            Line::Text => {
                ui.label(line);
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum Line {
    Title,
    Item,
    Text,
}

fn lines(text: &str) -> Vec<(Line, String)> {
    let from = text.find("## New in").unwrap_or(0);
    let mut out = vec![];
    for (n, line) in text[from..].lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('|')).enumerate() {
        let plain = |l: &str| l.replace("**", "").replace('`', "");
        // (the notes of the versions before come after)
        if n > 0 && line.starts_with("## ") {
            break;
        }
        out.push(match line {
            l if l.starts_with('#') => (Line::Title, plain(l.trim_start_matches('#').trim())),
            l if l.starts_with("- ") => (Line::Item, plain(&l[2..])),
            l if l.starts_with("**") && l.ends_with("**") => (Line::Title, plain(l)),
            l => (Line::Text, plain(l)),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_come_one_after_the_other() {
        let order = ["0.9.0", "0.30.0-alpha", "0.30.0-beta", "0.30.0-beta.2", "0.30.0-beta.10", "0.30.0-rc.1", "0.30.0", "0.30.1", "1.0.0-beta", "1.0.0", "1.10.0"];
        for w in order.windows(2) {
            assert!(Version::read(w[0]).unwrap() < Version::read(&format!("v{}", w[1])).unwrap(), "{w:?}");
        }
        // tags that are not versions (the first of them is on GitHub)
        for no in ["v020.0-beta", "1.2", "1.2.3.4", "nightly", "v1.x.0", ""] {
            assert_eq!(Version::read(no), None, "{no}");
        }
        assert!(Version::read(current()).is_some());
    }

    #[test]
    fn the_newest_release_is_found() {
        let release = |tag: &str, pre: bool, draft: bool| format!(r###"{{ "tag_name": "{tag}", "prerelease": {pre}, "draft": {draft}, "html_url": "https://github.com/Victor-477/Cryo-Gen/releases/tag/{tag}", "body": "## New in {tag}\n- **It** works" }}"###);
        let list = format!("[{}]", [release("v1.1.0", false, false), release("v020.0-beta", true, false), release("v1.3.0-beta", true, false), release("v1.2.0", false, false), release("v9.0.0", false, true)].join(","));
        let of = |mine: &str| newest(&list, mine).unwrap().map(|r| r.version);
        assert_eq!(of("1.0.0").as_deref(), Some("1.2.0"));
        assert_eq!(of("1.0.0-beta").as_deref(), Some("1.3.0-beta"));
        assert_eq!((of("1.2.0"), of("1.3.0-beta"), of("2.0.0-beta")), (None, None, None));
        assert_eq!(newest(&list, "1.0.0").unwrap().unwrap().page, format!("{PAGE}/tag/v1.2.0"));
        // a page of somewhere else is not opened
        let other = r#"[{ "tag_name": "v3.0.0", "html_url": "https://example.com/v3" }]"#;
        assert_eq!(newest(other, "1.0.0").unwrap().unwrap(), Release { version: "3.0.0".into(), page: PAGE.into(), notes: String::new() });
        assert!(newest("[]", "1.0.0").unwrap().is_none());
        assert!(newest(r#"{ "message": "API rate limit exceeded" }"#, "1.0.0").is_err() && newest("<html>", "1.0.0").is_err());
    }

    #[test]
    fn the_notes_are_read_without_their_marks() {
        let text = "Cryo Engine is…\n\n## Download\n| a | b |\n\n## New in 1.1\n\n**Sound**\n- **Echo**: `audio.echo` is new\nMore.\n\n## New in 1.0\n- old";
        let line = |k, t: &str| (k, t.to_string());
        assert_eq!(lines(text), [line(Line::Title, "New in 1.1"), line(Line::Title, "Sound"), line(Line::Item, "Echo: audio.echo is new"), line(Line::Text, "More.")]);
        // the notes of this version
        let now = lines(include_str!("../../../docs/release-notes.md"));
        assert!(now.len() > 5 && now[0].1.contains("New in"));
    }
}
