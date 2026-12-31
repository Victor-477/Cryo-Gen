//! Cryo Engine — 3D editor with scripting in the Cryo language.
//!
//! Usage: `cryo [project_folder] [--play | --game]`

// Release builds on Windows should not open a console window next to the editor.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
mod i18n;
mod api;
mod anim;
mod app;
mod area_ui;
mod areas;
mod ashen;
mod assets;
mod audio;
mod bench;
mod bus;
mod autosave;
mod check;
mod clips;
mod mesh_edit;
mod mesh_ops;
mod csg;
mod rereading;
mod unfold;
mod updates;
mod uv_ui;
mod pace;
mod pose;
mod animator;
mod anim_ui;
mod debug_ui;
mod decal;
mod decal_ui;
mod meshmode;
mod morph;
mod highlight;
mod history;
mod outpost;
mod panels;
mod physics;
mod physics_rapier;
mod format;
#[cfg(test)]
mod format_tests;
mod fx;
mod fbx;
mod texcomp;
mod nav;
mod net;
mod online;
#[cfg(all(test, target_os = "linux"))]
mod offscreen;
mod nav_ui;
mod navbake;
mod navmesh;
mod prefab;
mod prefab_edit;
mod prefab_ui;
mod preview;
mod project;
mod project_ui;
mod puppet;
mod outline;
mod complete;
mod typing;
mod find;
mod names;
mod script_ui;
mod qte;
mod ragdoll;
mod render;
#[cfg(all(test, target_os = "linux"))]
mod render_tests;
mod retarget;
mod runtime;
mod scene;
mod select;
mod settings;
mod skel;
mod sound;
mod timeline;
mod icon;
mod input;
mod made;
mod menus;
mod hud;
mod rpg;
mod free_assets;
mod terrain;
mod texts;
mod texts_ui;
mod terrain_mode;
mod ground;
mod plants;
mod tutorial;
mod video;
mod voice;
mod viewport;
mod walker;

use eframe::egui;
use std::path::PathBuf;

/// What the command line asked for.
#[derive(Debug, Default, PartialEq)]
struct Args {
    project: Option<PathBuf>,
    play: bool,
    game: bool,
    ashen: bool,
    outpost: bool,
    help: bool,
    /// Seconds to measure for, with `--bench`.
    bench: Option<f32>,
    /// Then also what each part of the picture costs.
    costs: bool,
    /// Seconds to play for, with `--check`.
    check: Option<f32>,
    /// Folder to export the game to, and the engine program to put in it.
    export: Option<PathBuf>,
    runtime: Option<PathBuf>,
    /// Folder for the files that the packages of the engine take (see scripts/package.sh).
    package: Option<PathBuf>,
    version: bool,
    /// The game is open to other computers, at this port; or it is played in the one of another.
    host: Option<u16>,
    join: Option<String>,
}

fn usage() -> String {
    tr!(
        "Cryo Engine

Usage: cryo [project_folder] [--play | --game | --bench[=seconds] | --check[=seconds]] [--ashen | --outpost]
       cryo project_folder --export folder [--runtime program]

  project_folder   opens that project (an empty or new folder gets the example game);
                   without it, the last project opened
  --play           opens the editor with the game running
  --game           runs only the game, as when exported
  --bench[=secs]   runs the game, measures it, writes bench-report.txt in the project and quits
  --costs          with --bench: also measures what each part of the picture costs (about a
                   minute more)
  --check[=secs]   plays the game by itself (10 seconds) and tells if something is wrong: errors
                   in the Console or a black screen; ends with code 1 then, for automatic tests
  --export folder  writes the game to that folder, ready to run without the editor, with the
                   title, icon, version and first scene of its Project settings; opens no window
  --runtime file   with --export: the `cryo` program of another system, to export for it
  --ashen          creates the Ashen Keep example game in the folder (if it has no scene) and opens it
  --outpost        the same with the Outpost Kestrel example
  --host[=port]    runs the game and lets other computers of the network in, as the players after
                   the first one (an experiment: see docs/multijogador.md)
  --join address   plays in the game of the computer at that address, with the same project
  --version        says which version this is",
        "Cryo Engine

Uso: cryo [pasta_do_projeto] [--play | --game | --bench[=segundos] | --check[=segundos]] [--ashen | --outpost]
     cryo pasta_do_projeto --export pasta [--runtime programa]

  pasta_do_projeto   abre esse projeto (uma pasta vazia ou nova ganha o jogo de exemplo);
                     sem ela, o último projeto aberto
  --play             abre o editor com o jogo rodando
  --game             roda só o jogo, como quando exportado
  --bench[=seg]      roda o jogo, mede, escreve bench-report.txt no projeto e sai
  --costs            com --bench: mede também quanto custa cada parte da imagem (cerca de um
                     minuto a mais)
  --check[=seg]      joga sozinho (10 segundos) e diz se algo está errado: erros no Console ou
                     uma tela preta; nesse caso termina com o código 1, para testes automáticos
  --export pasta     grava o jogo nessa pasta, pronto para rodar sem o editor, com o título, o
                     ícone, a versão e a primeira cena das Configurações do projeto; não abre janela
  --runtime arquivo  com --export: o programa `cryo` de outro sistema, para exportar para ele
  --ashen            cria o jogo de exemplo Ashen Keep na pasta (se ela não tem cena) e abre
  --outpost          o mesmo com o exemplo Outpost Kestrel
  --host[=porta]     roda o jogo e deixa outros computadores da rede entrarem, como os jogadores
                     depois do primeiro (um experimento: veja docs/multijogador.md)
  --join endereço    joga no jogo do computador com esse endereço, com o mesmo projeto
  --version          diz que versão é esta"
    )
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args::default();
    let mut only_paths = false;
    let seconds = |arg: &str, name: &str, default: f32| -> Result<f32, String> {
        let Some(text) = arg[name.len()..].strip_prefix('=') else { return Ok(default) };
        let secs: f32 = text.parse().map_err(|_| tr!("`{arg}`: the time is a number of seconds, as in {name}={default}", "`{arg}`: o tempo é um número de segundos, como em {name}={default}"))?;
        Ok(if secs.is_finite() { secs.clamp(1.0, 600.0) } else { default })
    };
    // `--name value` or `--name=value`
    let path = |arg: &str, name: &str, next: &mut dyn Iterator<Item = String>| -> Result<PathBuf, String> {
        let value = match arg[name.len()..].strip_prefix('=') {
            Some(v) => Some(v.to_string()),
            None => next.next().filter(|v| !v.starts_with('-')),
        };
        value.filter(|v| !v.is_empty()).map(PathBuf::from).ok_or_else(|| tr!("`{name}` needs a path after it", "falta um caminho depois de `{name}`"))
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            _ if only_paths => out.project = Some(PathBuf::from(arg)),
            "--" => only_paths = true,
            "--play" => out.play = true,
            "--game" => out.game = true,
            "--ashen" => out.ashen = true,
            "--outpost" => out.outpost = true,
            "-h" | "--help" => out.help = true,
            "-V" | "--version" => out.version = true,
            h if h == "--host" || h.starts_with("--host=") => {
                let port = h.strip_prefix("--host=").map_or(Ok(net::PORT), |p| p.parse());
                out.host = Some(port.map_err(|_| tr!("`{h}`: the port is a number up to 65535", "`{h}`: a porta é um número até 65535"))?);
            }
            j if j == "--join" || j.starts_with("--join=") => {
                let address = path(j, "--join", &mut args).map_err(|_| tr!("`--join` needs the address of the host after it, like 192.168.0.10", "falta o endereço do anfitrião depois de `--join`, como 192.168.0.10"))?;
                out.join = Some(address.to_string_lossy().into_owned());
            }
            b if b == "--bench" || b.starts_with("--bench=") => out.bench = Some(seconds(b, "--bench", 20.0)?),
            "--costs" => out.costs = true,
            c if c == "--check" || c.starts_with("--check=") => out.check = Some(seconds(c, "--check", 10.0)?),
            e if e == "--export" || e.starts_with("--export=") => out.export = Some(path(e, "--export", &mut args)?),
            p if p == "--package-files" || p.starts_with("--package-files=") => out.package = Some(path(p, "--package-files", &mut args)?),
            r if r == "--runtime" || r.starts_with("--runtime=") => out.runtime = Some(path(r, "--runtime", &mut args)?),
            // the Finder of older macOS versions adds this to every program it opens
            p if p.starts_with("-psn_") => {}
            // a mistyped option must not become the name of a new project folder
            o if o.starts_with('-') && o.len() > 1 => return Err(tr!("unknown option `{o}`", "opção desconhecida `{o}`")),
            _ => out.project = Some(PathBuf::from(arg)),
        }
    }
    if out.export.is_some() && out.project.is_none() {
        return Err(tr!("`--export` needs the folder of the project: cryo project_folder --export folder", "`--export` precisa da pasta do projeto: cryo pasta_do_projeto --export pasta"));
    }
    if out.host.is_some() && out.join.is_some() {
        return Err(tr!("choose between `--host` and `--join`", "escolha entre `--host` e `--join`"));
    }
    if out.costs && out.bench.is_none() {
        return Err(tr!("`--costs` goes with `--bench`", "`--costs` é usado com `--bench`"));
    }
    if out.runtime.is_some() && out.export.is_none() {
        return Err(tr!("`--runtime` goes with `--export`", "`--runtime` é usado com `--export`"));
    }
    Ok(out)
}

/// `cryo project --export folder`: the code the program ends with.
fn export(project: &std::path::Path, dest: &std::path::Path, runtime: Option<&std::path::Path>) -> i32 {
    let done = project::export_project(project, dest, runtime);
    for p in project::take_problems() {
        eprintln!("{p}");
    }
    match done {
        Ok(out) => {
            println!("{}", tr!("Game exported: {}", "Jogo exportado: {}", out.display()));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// What the packages of the engine take: its icon as each system wants it, and on Windows the
/// program with that icon.
fn package_files(folder: &std::path::Path) -> Result<(), String> {
    let icon = icon::cryo();
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let write = |name: &str, bytes: Vec<u8>| std::fs::write(folder.join(name), bytes).map_err(|e| e.to_string());
    write("cryo.png", icon::png(&icon))?;
    write("cryo.ico", icon::ico(&icon))?;
    write("cryo.icns", icon::icns(&icon))?;
    write("side.bmp", icon::setup_picture(&icon))?;
    if cfg!(windows) {
        let program = std::env::current_exe().and_then(std::fs::read).map_err(|e| e.to_string())?;
        write("cryo.exe", icon::brand_exe(program, &icon, "Cryo Engine", updates::current(), "Cryo Engine")?)?;
    }
    Ok(())
}

/// A Windows program with windows has no console of its own: what it writes goes to the one it
/// was called from.
#[cfg(windows)]
fn use_console_of_caller() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    unsafe { AttachConsole(u32::MAX) };
}
#[cfg(not(windows))]
fn use_console_of_caller() {}

fn main() -> eframe::Result {
    if std::env::args().skip(1).any(|a| a.starts_with('-')) {
        use_console_of_caller();
    }
    let settings = settings::Settings::load();
    i18n::set_lang(i18n::Lang::from_code(&settings.language));
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n\n{}", usage());
            std::process::exit(2);
        }
    };
    if args.help {
        println!("{}", usage());
        return Ok(());
    }
    if args.version {
        println!("Cryo Engine {}", updates::current());
        return Ok(());
    }
    if let Some(folder) = &args.package {
        if let Err(e) = package_files(folder) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Some(secs) = args.bench {
        let _ = bench::SECONDS.set(secs);
        if args.costs {
            let _ = bench::COSTS.set(());
        }
    }
    if let Some(secs) = args.check {
        let _ = check::SECONDS.set(secs);
    }
    let mut project_dir = args.project;
    let (host, join) = (args.host, args.join);
    let (autoplay, game_flag) = (args.play, args.game || args.bench.is_some() || args.check.is_some() || host.is_some() || join.is_some());
    let (ashen_flag, outpost_flag) = (args.ashen, args.outpost);
    if ashen_flag {
        let dir = project_dir.clone().unwrap_or_else(|| settings::default_project_dir().with_file_name("AshenKeep"));
        if project::list_files(&dir, project::SCENE_EXT).is_empty() {
            if let Err(e) = ashen::create(&dir) {
                eprintln!("{e}");
            }
        }
        project_dir = Some(dir);
    }
    if outpost_flag {
        let dir = project_dir.clone().unwrap_or_else(|| settings::default_project_dir().with_file_name("OutpostKestrel"));
        if project::list_files(&dir, project::SCENE_EXT).is_empty() {
            if let Err(e) = outpost::create(&dir) {
                eprintln!("{e}");
            }
        }
        project_dir = Some(dir);
    }
    if let (Some(dir), Some(dest)) = (&project_dir, &args.export) {
        std::process::exit(export(dir, dest, args.runtime.as_deref()));
    }
    // Exported executable: finds the `game/` folder next to it and opens straight into the game.
    let bundled = if project_dir.is_none() { project::bundled_game() } else { None };
    // No folder given: reopen the last project, or fall back to the example in the user's home.
    let is_bundled = bundled.is_some();
    let project_dir = bundled.or(project_dir).unwrap_or_else(|| {
        settings
            .last_project
            .as_ref()
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(settings::default_project_dir)
    });
    let game = if is_bundled {
        project::read_game_config(&project_dir)
    } else if game_flag {
        Some(project::read_game_config(&project_dir).unwrap_or_else(|| project::GameConfig {
            title: project::ProjectFile::load(&project_dir).title_in(&project_dir),
            // the same scene the editor would open (a new folder gets the example game)
            scene: project::ensure_project(&project_dir).unwrap_or_default(),
        }))
    } else {
        None
    };
    let title = match &game {
        Some(g) => g.title.clone(),
        None => "Cryo Engine".to_string(),
    };
    let icon = match &game {
        Some(_) => project::ProjectFile::load(&project_dir).icon_in(&project_dir).0,
        None => icon::cryo(),
    };

    // CRYO_WINDOW=640x400: the size to open with (for automatic checks where there is no graphics card)
    let asked = std::env::var("CRYO_WINDOW").ok().and_then(|s| s.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?])));
    let (size, least) = asked.map_or(([1440.0, 880.0], [900.0, 560.0]), |s: [f32; 2]| (s, s));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_icon(icon::window(&icon))
            .with_inner_size(size)
            .with_min_inner_size(least),
        depth_buffer: 24,
        // the benchmark measures how fast frames can be made, not the screen's refresh rate
        glow_options: eframe::egui_glow::GlowConfiguration { vsync: bench::SECONDS.get().is_none() && settings.fps() != 0, ..Default::default() },
        ..Default::default()
    };
    let result = eframe::run_native(
        "Cryo Engine",
        options,
        Box::new(move |cc| {
            let mut app = app::App::new(cc, project_dir, autoplay, game, settings);
            if let Some(port) = host {
                app.st.host_game(port);
            } else if let Some(address) = join {
                app.st.join_game(&address);
            }
            Ok(Box::new(app))
        }),
    );
    if result.is_ok() {
        // what `--check` found
        std::process::exit(check::EXIT.load(std::sync::atomic::Ordering::Relaxed));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn the_command_line_is_read_and_mistakes_are_told() {
        assert_eq!(args(&[]).unwrap(), Args::default());
        assert_eq!(args(&["my game", "--play"]).unwrap(), Args { project: Some("my game".into()), play: true, ..Default::default() });
        assert_eq!(args(&["--bench"]).unwrap().bench, Some(20.0));
        assert_eq!(args(&["--bench=5", "x"]).unwrap(), Args { project: Some("x".into()), bench: Some(5.0), ..Default::default() });
        assert!(args(&["--bench=soon"]).is_err());
        assert!(args(&["x", "--bench", "--costs"]).unwrap().costs && args(&["x", "--costs"]).is_err());
        assert!(args(&["--pley"]).is_err(), "not a folder called --pley");
        assert_eq!(args(&["-psn_0_12345"]).unwrap(), Args::default());
        assert_eq!(args(&["--", "--odd-folder"]).unwrap().project, Some("--odd-folder".into()));
        assert!(args(&["--help"]).unwrap().help);
        assert_eq!(args(&["x", "--check=3"]).unwrap().check, Some(3.0));
        assert_eq!(args(&["x", "--check"]).unwrap().check, Some(10.0));
        let export = args(&["x", "--export", "out", "--runtime=cryo.exe"]).unwrap();
        assert_eq!((export.export, export.runtime), (Some("out".into()), Some("cryo.exe".into())));
        assert!(args(&["x", "--export"]).is_err() && args(&["x", "--export", "--play"]).is_err(), "needs a folder");
        assert!(args(&["--export", "out"]).is_err(), "needs a project");
        assert!(args(&["x", "--runtime", "cryo.exe"]).is_err(), "only with --export");
        assert_eq!((args(&["x", "--host"]).unwrap().host, args(&["--host=5000"]).unwrap().host), (Some(net::PORT), Some(5000)));
        assert_eq!(args(&["x", "--join", "10.0.0.2:5000"]).unwrap().join, Some("10.0.0.2:5000".into()));
        assert!(args(&["--host=70000"]).is_err() && args(&["--join"]).unwrap_err().contains("192.168.0.10") && args(&["--host", "--join=a"]).is_err());
        for flag in ["--play", "--game", "--bench", "--costs", "--check", "--export", "--runtime", "--ashen", "--outpost", "--host", "--join"] {
            for lang in i18n::Lang::ALL {
                i18n::set_lang(lang);
                assert!(usage().contains(flag), "{flag} is explained in {}", lang.name());
            }
        }
    }
}
