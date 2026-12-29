# ❄ Cryo Engine

[![CI](https://github.com/Victor-477/Cryo-Gen/actions/workflows/ci.yml/badge.svg)](https://github.com/Victor-477/Cryo-Gen/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Victor-477/Cryo-Gen?include_prereleases&label=download)](https://github.com/Victor-477/Cryo-Gen/releases)
[![License: GPL v3](https://img.shields.io/badge/license-GPLv3-blue.svg)](LICENSE)

A native 3D game engine (Rust + OpenGL) with a Unity/Unreal-style visual editor. Games are scripted in **Cryo**, a small, safe language made for the engine.

![The Cryo Engine editor](docs/img/editor.png)

**[Documentation](https://victor-477.github.io/Cryo-Gen/)** · **[Download](https://github.com/Victor-477/Cryo-Gen/releases)** · [Run from source](#run-from-source) · [The Cryo language](#the-cryo-language) · [Example game](#example-game-frostpeak-isles)

## Download

Pre-built editors for Windows, macOS and Linux are on the [Releases page](https://github.com/Victor-477/Cryo-Gen/releases). Windows has an installer (`-setup.exe`, no administrator needed) and Linux an `.AppImage`; the zips of the three systems run without installing anything. The editor says when there is a new version.

On first launch the editor creates the example project in `~/CryoProjects/FrostpeakIsles` and starts a short welcome tour.

> **macOS:** the app is not signed. The first time, right-click **Cryo Engine.app** and choose **Open**.

## Run from source

Requires [Rust](https://rustup.rs). On Linux, also install `libasound2-dev` (audio) and `libudev-dev` (gamepads).

```bash
git clone https://github.com/Victor-477/Cryo-Gen.git
cd Cryo-Gen
cargo run --release
```

Other ways to start:

```bash
cargo run --release -- path/to/MyGame   # open (or create) a project in that folder
cargo run --release -- --play           # start in Play mode
cargo run --release -- MyGame --game    # run only the game, without the editor
cargo run --release -- MyGame --export out   # export it without opening a window
cargo run --release -- MyGame --check   # play it by itself; fails on errors or a black screen
cargo test                              # language, physics, import and example-game tests
```

## What is in the box

| | |
|---|---|
| **Editor** | Dockable panels (Hierarchy, Scene, Game, Inspector, Content, Console, script editor), move/rotate/scale gizmos with snapping, several objects at once (align, distribute, group, drop to the floor), undo/redo with a named history, unsaved work recovered after a crash, parent/child entities, Play/Pause/Stop. |
| **Performance** | Skeletal animation runs on the graphics card, objects out of view are skipped, and physics only tests bodies that are near each other. |
| **Rendering** | Primitives and imported models (`.obj`, `.gltf`, `.glb`, `.fbx`), physically based materials (colour, normal, roughness, metal, occlusion and glow maps), compressed textures (BC1/BC3/BC5, `.dds` and `.ktx2` too) with anisotropic filtering, directional/point/spot lights, up to 256 lamps in view (a hundred torches in a hall), sharp shadows from the sun near and far and from every point light and spotlight, sky gradient, distance fog, relief lighting, sky reflections, glowing materials, glass that shows what is behind and inside it, smoke that meets walls without an edge, temporal anti-aliasing (or MSAA) that keeps fences and leaves from flickering, automatic levels of detail (animated models too), screen-space global illumination, terrains sculpted and painted with a brush in the Scene (heights, up to 8 layers of ground, grass and trees) or made from height maps, large worlds made of areas that come and go as the player walks, without loading screens. Games open on a main menu designed in File > Game menus (buttons, actions, title, logo, background, colours), with pause and options screens, screens of your own, game options scripts read with `option()`, loading screens between levels, confirmations, custom fonts and sounds. A HUD editor places bars, texts, pictures, minimap, skill bar and messages over the game. Particle emitters with 13 ready effects (fire, smoke, sparks, snow, rain, magic...) play in the editor and in games. RPG systems (inventory and equipment, levels and experience, skill bar with cooldowns, talent tree) are switched on per game; Ashen Keep uses them. Gamepads work out of the box and every control can be remapped by the player; linked prefabs (overrides, variants, nested prefabs) and `scene.load` make multi-level games. Cutscenes are made on the Timeline (cameras, subtitles, fades, quick time events) or imported as video. Exported games have a pause menu with graphics quality (High, Medium, Low), frame-rate limit (30, 60, 120, none) and full screen. |
| **Post-processing** | Bloom, ambient occlusion, screen-space reflections, filmic tone curve, vignette (per scene). |
| **Physics** | Two engines per scene: Cryo's classic physics or Rapier (stable stacks, joints, character controller for steps and slopes, rag dolls made from any skeleton, continuous collision detection). Box, sphere, triangle-mesh and terrain colliders, triggers, collision layers, contact events with normals. |
| **Scripting** | The Cryo language: typed, with maps, `match`, state machines, global events and files shared between scripts. A script saved while the game runs changes it at once. Script properties are editable in the Inspector. A debugger with breakpoints (with conditions too) that records every step of the event to walk through, and a profiler of every part of the frame. |
| **Script editor** | Suggestions with help for everything the engine has and the project's own names, errors as you type, go to definition, find and replace in every script, a tab for each file. |
| **Animation** | Timeline with keyframes, real-time clips started from scripts, cutscenes with camera cuts, and events fired at exact instants. Timers in scripts (`after`, `every`). Skeletal animation from rigged glTF and FBX models, with their own clips or the ones of other files (Mixamo's "without skin", or another character's) fitted to their bodies: cross-fades, mixing two clips (walk/run), layers masked to part of the skeleton, an Animator state machine with a graph editor and 2D mixes, root motion, and inverse kinematics (feet on the ground, head looking at a target, hands reaching). Faces: the morphs of a model (smiles, blinks) moved by its clips, scripts, sliders and the Timeline, and mouths that follow a recording. Timeline curves with Bézier handles, copy/paste of keys and the motion path in the Scene. |
| **Quick time events** | `qte.press("e", 1.5)` shows the prompt and answers with `on qte_success` / `on qte_fail`; also mash, hold and sequences, from scripts or from the Timeline. |
| **First person** | One menu item creates a first-person player: mouse look, walk, run, jump. |
| **Several players** | Up to four people on one computer: `input.player(2)` reads what the second one does, gamepads are shared out, and the screen is divided among the cameras of the players, with a HUD for each. One menu item creates two players. The same game on several computers of a network is an experiment ([docs/multijogador.md](docs/multijogador.md), in Portuguese). |
| **Modelling** | Edit Mesh mode: select vertices, edges or faces, move, extrude, inset, subdivide, merge, fill, loop cut, bevel, edge loops and rings, live mirror, booleans (union, subtract, intersect) that keep the texture, several materials per mesh, texture projection (box, planar, cylinder, sphere) and a UV window that unfolds the mesh at its seams, to place it on the picture by hand and paint over its outline; saved as `.obj` + `.mtl`. |
| **Audio** | Sounds that go along with objects, heard from their side and distance while they play, with pitch and loops; echo zones (cave, hall, tunnel...); channels for effects, music, voices and ambience, with sliders for who plays and fades for scripts (`.wav`, `.ogg`, `.mp3`). |
| **Effects** | Particles: sparks, smoke, dust, fire, embers, magic, explosions. Decals: pictures projected onto surfaces (bullet holes, blood, cracks, puddles, signs), placed in the editor or left by scripts. |
| **Gameplay** | Navigation baked from the level (slopes, steps, several floors) with Nav Agents that walk, chase, steer around each other, jump gaps and drop from ledges; a door that opens in the game becomes a way at once; saving values between sessions. |
| **Camera tools** | Fly, orbit, pan, zoom, trackpad gestures, orthographic axis views, framing, bookmarks. |
| **Export** | One menu item (or a command line) produces a standalone game with its own icon, for your system or for another one. |
| **Tutorials** | Twelve guided tours inside the editor (Help > Tutorials, or F1). |
| **Games in several languages** | The texts of the menus, HUD, scenes and scripts go to a table that any spreadsheet program opens; the game starts in the language of the player's computer, and Options changes it. The examples come in English and Portuguese. |
| **Languages** | English interface, with Portuguese as a second language (🌐 menu, top right). |

## The Cryo language

Each `.cryo` file defines one `script`, attached to an entity in the Inspector.

```cryo
script Coin {
    prop spin: num = 160            // editable in the Inspector

    on update(dt) {                 // every frame
        self.rotate(vec3(0, spin * dt, 0))
    }

    on collide(other, normal) {     // on contact
        if other.name == "Player" {
            other.send("coin")      // runs `on coin()` in the player's script
            audio.play("sounds/coin.wav")
            self.destroy()
        }
    }
}
```

- **Types:** `num`, `bool`, `text`, `vec3`, `entity`, `list`, `map`, `any`. Annotations are optional and checked when present.
- **Safe by default:** `let` is immutable, conditions must be `bool`, and division by zero, out-of-range indexes, `nil` access and runaway loops become clear errors with a line number. A broken script is disabled; the editor keeps running.

The full reference (syntax, built-in functions and the engine API) is in the [documentation](https://victor-477.github.io/Cryo-Gen/#language).

## Example game: Frostpeak Isles

A small 3D platformer that ships as the default project, built only with editor primitives and a dozen short Cryo scripts. It opens with a cutscene made in the Timeline.

![Frostpeak Isles](docs/img/game.png)

| Move | Keys |
|---|---|
| Run / jump | `WASD` / `Space` |
| Triple jump | three jumps in a row while running |
| Backflip / long jump | `Shift` + `Space` standing still / while running |
| Ground pound | `Shift` in the air |
| Wall jump | jump against a wall, then `Space` |
| Throw the cap | `F` or click; hold to keep it hovering, then jump onto it to bounce |
| Capture | hit a Hopper with the cap to control it; `E` leaves |
| Camera | arrow keys or right-drag, wheel zooms |

Collect the five Frost Shards. Every mechanic is covered by an automated play-through test in `crates/cryo-editor/src/runtime.rs`.

## Example game: Ashen Keep

A medieval hack and slash with one complete level: the outer bailey, the courtyard and the great hall, where the Ashen Warden waits. Create it with **File > New example: Ashen Keep**, or `cargo run --release -- path/to/empty/folder --ashen`.

![Ashen Keep](docs/img/ashen.png)

| Action | Keys |
|---|---|
| Move / look | `WASD` / mouse (`Tab` frees the mouse) |
| Attack (three-hit combo) | left click or `J` |
| Heavy blow | right click or `K` |
| Roll (brief invulnerability) | `Space` |
| Block | hold `Shift` |
| Potion | `Q` |
| Finisher | `F`, when asked |

It shows the engine's newer features working together: rigged, animated characters, state machines in Cryo (`Hero.cryo`, `Enemy.cryo`, `Boss.cryo`), global events that open the gates, HUD bars, a Timeline cutscene and a quick time event to finish the boss. Every model and texture is generated by `tools/make_ashen_assets.py`; the sounds are synthesised. The level is covered by automated play-through tests in `crates/cryo-editor/src/ashen.rs`.

The models are generated from code and textured. The level uses physically based materials with normal maps, coloured lights, shadows, fog and post-processing; it is still not a match for current big-budget games.

## Example game: Outpost Kestrel

A first-person shooter with one complete level in three sectors: the yard, the warehouse and the reactor room. Create it with **File > New example: Outpost Kestrel**, or `cargo run --release -- path/to/empty/folder --outpost`.

![Outpost Kestrel](docs/img/outpost.png)

`WASD` moves, the mouse aims, left click fires, `R` reloads, `Shift` runs, `Space` jumps. Clear each sector of security drones to open the next door, then destroy the three coolant nodes of the reactor.

It shows first-person play in the engine: shots are `scene.raycast(...)` rays, drones check line of sight the same way, and the scene uses relief lighting (textures bump the light without normal maps) with coloured point lights at night. Models and textures come from `tools/make_outpost_assets.py`. It uses the post-processing effects (bloom, ambient occlusion, screen-space reflections), shadows from the yard lamps and 1024 x 1024 textures. The hands are high resolution (about 118,000 triangles, three joints per finger, made by `tools/make_hands.py`) and animate with Idle, Fire and Reload; the compound sits in a basin of ridges (a terrain). It is still short of a commercial shooter: one level, one weapon, one kind of enemy.

## Repository layout

```
crates/
  cryo-lang/       the Cryo language: lexer, parser, interpreter (no dependencies)
  cryo-editor/
    src/scene.rs     entities, components, .cryoscene (JSON) serialisation
    src/assets.rs    model (.obj, .gltf, .glb) and texture import
    src/fbx.rs       FBX models through ufbx (meshes, materials, skeletons, takes)
    src/texcomp.rs   compressed textures: BC formats, .dds/.ktx2, compression cache
    src/prefab.rs    linked prefabs: overrides, variants, nested prefabs
    src/prefab_ui.rs prefab bar in the Inspector, Apply / Revert / Unpack
    src/prefab_edit.rs editing a prefab by itself
    src/render/      OpenGL renderer: what a frame shows (mod.rs), copies drawn together (batch.rs),
                     meshes and pictures on the card (gpu.rs), shaders and effects (post.rs)
    src/physics.rs   gravity and collisions (oriented boxes and spheres)
    src/audio.rs     sounds and music: channels, places, who hears
    src/bus.rs       the mixer of the sound effects: sides, pitch, echo
    src/sound.rs     the Sound and Echo zone components, sounds in scripts
    src/anim.rs      animation clips: tracks, keys, timed events
    src/skel.rs      skeletal animation of rigged models
    src/retarget.rs  clips of one body on another
    src/clips.rs     the files that a model takes clips from
    src/qte.rs       quick time events
    src/timeline.rs  Timeline panel
    src/mesh_edit.rs editable polygon mesh and modelling operations
    src/csg.rs       booleans between solids
    src/meshmode.rs  Edit Mesh mode in the Scene
    src/unfold.rs    laying a mesh flat for its texture (seams, parts, arranging)
    src/uv_ui.rs     the UV window
    src/runtime.rs   Play mode: connects Cryo scripts to the scene
    src/runtime/live.rs script files during Play: new versions, breakpoints
    src/api.rs       what scripts can use, from the table in api.txt
    src/script_ui.rs the script editor; find.rs (search), complete.rs (suggestions),
                     outline.rs and names.rs (what is in the scripts and the project),
                     typing.rs (what the keys do), highlight.rs (colours)
    src/debug_ui.rs  the Debugger window
    src/viewport.rs  Scene and Game tabs, editor camera, gizmos, picking
    src/select.rs    several objects at once: selection, group, align, snapping
    src/history.rs   undo and redo, keeping only what changed
    src/autosave.rs  the copy of unsaved work and its recovery
    src/panels.rs    Hierarchy, Inspector, Content, Console
    src/tutorial.rs  built-in guided tours
    src/i18n.rs      interface languages
    src/texts.rs     the texts of a game in several languages (texts.csv); texts_ui.rs its window
    src/updates.rs   the notice of new versions
    src/online.rs    a game on several computers (an experiment): what the host tells and what a guest
                     shows; net.rs the connections and the messages, runtime/watch.rs the running game
    src/app_tests.rs the whole editor driven in tests without a window, random clicks included
    src/project.rs   project on disk, example game, import and export
    src/project_ui.rs the Project settings window
    src/format.rs    versions of the file formats, and bringing older files up to date
    src/icon.rs      the game's icon in windows and exported programs
    src/check.rs     `--check`: plays a game by itself and says if it works
    src/app.rs       editor state, menus, toolbar, layout
    src/ashen.rs     the Ashen Keep example: level layout, sounds, play-through tests
    src/outpost.rs   the Outpost Kestrel example (first-person shooter)
    template/        scripts and generated assets of the example games
tools/             make_ashen_assets.py, make_outpost_assets.py, make_hands.py, make_terrains.py, make_rpg_icons.py:
                   build the example games' models, textures and terrains
docs/              documentation site (GitHub Pages)
scripts/           package.sh (zips, installer.nsi for Windows, AppImage), checks of games and packages
```

## Free assets

The example games ship free fonts (Cinzel Decorative, Alegreya Sans, Orbitron, Rajdhani: SIL Open Font License 1.1, from Google Fonts) and sounds by Kenney (UI Audio, RPG Audio, Music Jingles: CC0 1.0). They live in `crates/cryo-editor/template/free/` with their licences, and every example project gets them with a `CREDITS.txt`. The item, skill and talent icons are drawn by `tools/make_rpg_icons.py`.

## Known limits (0.30.0-beta)

What comes next is in the [development plan](docs/plano.md) (in Portuguese).

- Skeletal animation: up to 1,024 joints on the graphics card (more fall back to the CPU). IK is two-bone (legs and arms) plus the head; no full-body solver, and bones are found by name unless chosen in the Inspector.
- Modelling: `.obj` models. Booleans are meant for closed solids. A face has no holes in it: a wall with a window is made of several faces.
- Bounced light is screen-space: light from things outside the view, or hidden behind others, does not bounce.
- Terrains have one height for each place (no caves), and the plants on them do not move with the wind.
- Shadows: the first directional light, point lights and spotlights; not the other directional lights nor the lights of effects.
- Lights: 4 directional and 256 lamps (the nearest ones that light something in view), per view.
- Decals: up to 1,024 in a view, of which 300 left by scripts (then the oldest go away); not on what a skeleton moves.
- Physics: mesh colliders are for static bodies. The classic physics uses a simplified model for rotating bodies (stacks are not stable); choose Rapier in Scene settings for that. Joints, the character controller, rag dolls and CCD need Rapier.
- The macOS app is not signed. (`scripts/check-mac.command` builds, tests and measures speed on a Mac.)
- Video cutscenes: MP4/MOV/WebM need ffmpeg on the computer where the game is made (GIFs and folders of pictures do not); videos are kept at up to 1280 x 720, 24 frames a second.
- Gamepads: up to four players, and each view of a split screen is drawn in full (two players cost about twice as much). Tested with a recorded controller (`CRYO_FAKE_PAD`), not yet with every brand.
- Several computers in one game (`--host`, `--join`): an experiment, tested on one computer with a simulated network; for networks that you trust.
- Particles are simulated on the CPU (up to 12 000 at once).
- KTX2 textures in Basis Universal are not supported (BC formats are).

## License

Distributed under the [GNU GPL v3](LICENSE).
