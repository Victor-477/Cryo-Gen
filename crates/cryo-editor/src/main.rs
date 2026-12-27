//! Cryo Engine — 3D editor with scripting in the Cryo language.
//!
//! Usage: `cryo [project_folder] [--play | --game]`

// Release builds on Windows should not open a console window next to the editor.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
mod i18n;
mod anim;
mod app;
mod ashen;
mod assets;
mod audio;
mod mesh_edit;
mod mesh_ops;
mod pose;
mod animator;
mod anim_ui;
mod debug_ui;
mod meshmode;
mod highlight;
mod history;
mod outpost;
mod panels;
mod physics;
mod physics_rapier;
mod fx;
mod fbx;
mod texcomp;
mod nav;
mod navmesh;
mod post;
mod prefab;
mod prefab_ui;
mod project;
mod qte;
mod render;
mod runtime;
mod scene;
mod select;
mod settings;
mod skel;
mod timeline;
mod input;
mod menus;
mod hud;
mod rpg;
mod free_assets;
mod terrain;
mod tutorial;
mod video;
mod viewport;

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
}

const USAGE: &str = "Cryo Engine

Usage: cryo [project_folder] [--play | --game | --bench[=seconds]] [--ashen | --outpost]

  project_folder   opens that project (an empty or new folder gets the example game);
                   without it, the last project opened
  --play           opens the editor with the game running
  --game           runs only the game, as when exported
  --bench[=secs]   runs the game, measures it, writes bench-report.txt in the project and quits
  --ashen          creates the Ashen Keep example game in the folder (if it has no scene) and opens it
  --outpost        the same with the Outpost Kestrel example";

fn parse_args(args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args::default();
    let mut only_paths = false;
    for arg in args {
        match arg.as_str() {
            _ if only_paths => out.project = Some(PathBuf::from(arg)),
            "--" => only_paths = true,
            "--play" => out.play = true,
            "--game" => out.game = true,
            "--ashen" => out.ashen = true,
            "--outpost" => out.outpost = true,
            "-h" | "--help" => out.help = true,
            "--bench" => out.bench = Some(20.0),
            b if b.starts_with("--bench=") => {
                let secs: f32 = b["--bench=".len()..].parse().map_err(|_| format!("`{b}`: the time is a number of seconds, as in --bench=20"))?;
                out.bench = Some(if secs.is_finite() { secs.clamp(1.0, 600.0) } else { 20.0 });
            }
            // the Finder of older macOS versions adds this to every program it opens
            p if p.starts_with("-psn_") => {}
            // a mistyped option must not become the name of a new project folder
            o if o.starts_with('-') && o.len() > 1 => return Err(format!("unknown option `{o}`")),
            _ => out.project = Some(PathBuf::from(arg)),
        }
    }
    Ok(out)
}

fn main() -> eframe::Result {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if args.help {
        println!("{USAGE}");
        return Ok(());
    }
    if let Some(secs) = args.bench {
        let _ = app::BENCH_SECONDS.set(secs);
    }
    let mut project_dir = args.project;
    let (autoplay, game_flag) = (args.play, args.game || args.bench.is_some());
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
    // Exported executable: finds the `game/` folder next to it and opens straight into the game.
    let bundled = if project_dir.is_none() { project::bundled_game() } else { None };
    let settings = settings::Settings::load();
    i18n::set_lang(i18n::Lang::from_code(&settings.language));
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
            title: project_dir.file_name().and_then(|n| n.to_str()).unwrap_or("Game").to_string(),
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

    // Anti-aliasing (MSAA). If the graphics card does not support it, run with CRYO_MSAA=0.
    let msaa: u16 = std::env::var("CRYO_MSAA").ok().and_then(|v| v.parse().ok()).unwrap_or(4);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([1440.0, 880.0])
            .with_min_inner_size([900.0, 560.0]),
        depth_buffer: 24,
        multisampling: msaa,
        // the benchmark measures how fast frames can be made, not the screen's refresh rate
        glow_options: eframe::egui_glow::GlowConfiguration { vsync: app::BENCH_SECONDS.get().is_none() && settings.fps() != 0, ..Default::default() },
        ..Default::default()
    };
    let result = eframe::run_native(
        "Cryo Engine",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, project_dir, autoplay, game, settings)))),
    );
    if result.is_err() && msaa > 0 {
        eprintln!("Hint: if this is a graphics configuration error, try again with CRYO_MSAA=0");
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
        assert!(args(&["--pley"]).is_err(), "not a folder called --pley");
        assert_eq!(args(&["-psn_0_12345"]).unwrap(), Args::default());
        assert_eq!(args(&["--", "--odd-folder"]).unwrap().project, Some("--odd-folder".into()));
        assert!(args(&["--help"]).unwrap().help);
        for flag in ["--play", "--game", "--bench", "--ashen", "--outpost"] {
            assert!(USAGE.contains(flag), "{flag} is explained");
        }
    }
}
