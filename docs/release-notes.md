Cryo Engine is a native 3D game engine with a visual editor, scripted in the Cryo language.

## Download

| System | File |
|---|---|
| Windows 10/11 (64-bit) | `CryoEngine-v1.0.0-beta-windows-x86_64-setup.exe` (installer) or `CryoEngine-v1.0.0-beta-windows-x86_64.zip` |
| macOS 11+ (Apple Silicon and Intel) | `CryoEngine-v1.0.0-beta-macos-universal.zip` |
| Linux (x86_64) | `CryoEngine-v1.0.0-beta-linux-x86_64.AppImage` (one file) or `CryoEngine-v1.0.0-beta-linux-x86_64.zip` |

Install, or unzip and run. On first launch the editor creates the example game in `~/CryoProjects/FrostpeakIsles` and starts a welcome tour.

**Windows:** the installer is not signed. If Windows says that it does not know it, choose **More info > Run anyway**.

**Linux:** the AppImage has to be marked as a program once: `chmod +x CryoEngine-*.AppImage`.

**macOS:** the app is not signed. Right-click **Cryo Engine.app** and choose **Open** the first time. If macOS still refuses, run `xattr -dr com.apple.quarantine "Cryo Engine.app"` in a terminal.

## New in 1.0.0-beta

**Publishing**
- **Games in several languages**: **File > Texts and languages…** gathers the texts of the menus, the HUD, the RPG lists, the scenes and the scripts in a table (`texts.csv`, that any spreadsheet program opens), and the game shows the translation without any change in the scripts. It starts in the language of the player's computer, and Options has the choice. Scripts have `translate(...)`, `language` and `on language_changed(code)`. The three examples come in English and Portuguese.
- **Projects of 1.0 open in every 1.x**: the files, the language and everything that scripts use are compared with the lists of 1.0 by the tests, that also open and play the examples as 0.3, 0.16, 0.21 and 0.28 made them. Menus, HUD, RPG lists, controls, effects and animators now say the version of their format, as scenes did. The options of a player are kept when a game with an older engine saves over them.
- **An installer for Windows and an AppImage for Linux**: the installer asks for no administrator, puts the engine in the Start menu, replaces the version that was there and leaves the projects alone when it is removed. The AppImage is one file that runs in any distribution. The zips are still there.
- **Notice of new versions**: once a day the editor reads the list of versions on GitHub and shows the new one, with what is in it, at the top right. Nothing is sent; **Help > Look for updates** turns it off. Games never do it.
- **A game on several computers** (an experiment): what was made for two players on one screen is played by up to four people of the same network, each with their own screen, without any change in the scripts: `cryo MyGame --host`, and `cryo MyGame --join address` on the others. See `docs/multijogador.md` (in Portuguese) for how it works, what was measured and what is missing.
- **A resolution that adjusts itself**: when the graphics card does not get to 60 frames per second (or to the limit in Options, if it is lower), the 3D picture of a running game is drawn with a little fewer pixels, and with more again when there is time to spare. Menus and texts stay sharp. Only with **Sharpness** on Auto, and in any quality but Ultra; `F3` tells how much of the height is left.
- `cryo --version`. The program for Windows and the app for macOS have the snowflake as their icon.

**Corrected**
- **Nothing could be drawn on a Mac** since 0.24: the editor and the games closed as soon as a scene showed, because the timer of the graphics card asked for a function that OpenGL has only in versions that macOS does not have. The tests that draw now have only what a Mac has, and the automatic checks play the examples on one.
- **The benchmark measured the main menu**, with the game stopped behind it, in games that have one: `--bench` closes it now. With `--costs` it also tells what each part of the picture costs.
- **Less work for each pixel**, which is where most of the time went on a Mac with a large screen. What is solid is drawn by a program of its own, that lets the cards of Apple skip what is hidden behind other things; and shadows, occlusion, bounced light, bloom and TAA read less to say the same. The picture does not change: in the scenes of the examples the mean difference is under a tenth of one of the 255 steps of a colour. By software, without a graphics card, their frames take 12 to 32% less time in our tests.
- **Fewer orders for the graphics card**: what it already knows (a value, a texture) is not told again, and of the shadows of lamps only what the camera sees is drawn again, in at most 8 pieces for each frame. A frame of Outpost Kestrel takes about 2,800 orders and not 9,200; one of Ashen Keep about 1,900 and not 4,800.
- The two maps with the shadows of what is far take turns while a game runs: half as many frames have to draw all four at once.
- **The menus of exported games did not answer to the mouse** (since 0.17), only to the keyboard and to gamepads: the main menu, the pause, the options, the inventory and the talents.
- **`input.json` with a mistake** was left aside without a word: the Console says what is wrong.
- **Long titles and buttons** of menus shrink to fit, and the heading of the inventory does not cover the line below it.
- **Exporting for another system** with a file that is not the engine's program (an installer, for example) is refused, instead of making a game that does not start.

486 tests of the engine and 47 of the language, the code of the manual included.

## New in 0.30.0-beta

**Large worlds**
- **Terrain brush**: **✏ Edit terrain**, in the Inspector, sculpts the ground with the mouse (raise, lower, smooth, flatten), paints up to 8 layers over it (six ready grounds, pictures of the project or only a colour) and plants grass, bushes, trees or any model. Plants are drawn many at a time and go away little by little with the distance; trunks stop characters, objects, rays and paths, in both physics engines. Undo by strokes, Ctrl+S, and the automatic saving keeps what was not saved.
- **Large worlds without loading screens**: an Area (**+ Create > Area**) brings another scene when a camera of the game gets near, and lets it go when everybody is far. It is read, prepared and sent to the graphics card in the background: in a test with two areas of a hundred objects and a terrain each, no part of the work of a frame took more than 3 ms. The Scene tab shows what areas bring, to be placed. From scripts: `scene.add(file, position)`, `scene.added(file)`, `on scene_added(file)`, `on scene_removed(file)`.
- **Navigation that follows the game**: a door that opens, a bridge that comes down or an area that arrives becomes a way at once, and agents without a way go on when there is one. Only the pieces of ground around what changed are worked out, in the background (about 3 ms for a gate of Ashen Keep; the whole level took 860 ms before and takes 65 ms now, in our tests). The Scene tab shows the walkable area live, also while the game runs.
- **Agents that jump**: they let themselves fall from ledges and jump over gaps, up to the sizes in **Scene settings > Navigation**, and take **jump links** (**+ Create > Jump link**) made by hand. Scripts hear `on jump(to, time)`.

**Modelling**
- **UV window**: in Edit Mesh, the faces lie on the picture of their material, to be unfolded, moved, turned and scaled by hand. **Unfold** opens a shape like cardboard, cut at the seams (**K** on edges); boxes, cylinders and cones are not stretched at all. **Save outline** gives a picture to paint over, and **Test pattern** shows where the texture is stretched.
- **Booleans keep the texture**: a door or a window in a painted wall leaves the bricks and the letters where they were. Faces that are not touched stay whole, the pieces of the others are joined, and no thin slivers or open edges are left (36,000 cuts between solids placed at random, all closed). They are fast with many faces too: 0.3 s for two balls of 4,224 faces each.
- **Modelling keeps the texture**: loop cuts, bevels, insets, subdivisions and extrusions left the faces they touched without their texture coordinates. An `.obj` with a texture made in another program also lost its coordinates when it was edited here; it keeps them now.

**Files**
- **Pictures and models changed by another program** are read again by the editor as soon as they are saved.
- **Terrain files changed by another program** (height map, painted layers, textures, the `.terrain` itself) are read again by the editor. The manual said so, but it did not happen.
- **`CRYO_LOG=1`** also writes what the Console says to the terminal, for exported games, that have no Console.

**Corrected**
- **Height maps of 513 × 513** are used whole. They were read with half of their places, 257.
- **Faces that go inwards**, such as an L, were drawn and clicked beyond their edges.
- **An agent without a way** looked for one in every frame; now it does when something changes or a few times a second.
- **Static models with many triangles start faster** with the Rapier engine: their weight, that nothing uses, was being worked out (up to 20 ms for a scene).

445 tests of the engine and 45 of the language, the code of the manual included.

## New in 0.29.0-beta

**Characters and physics**
- **Moving platforms carry who is on them**, sideways, up, down and turning, in both physics, and who jumps from one lands on the same spot. `self.ground` tells what one stands on. Platforms whose scripts carried the player themselves go on working.
- **Rag dolls**: `self.ragdoll(true, speed)` lets any model with bones fall from the pose it is in, thrown by the blow, and `self.ragdoll(false)` gets it up. The pieces, their weights and how far each joint turns come from the model and its clips. The dead of Ashen Keep fall down the stairs now.
- **The three examples run on Rapier**, with a character controller of the engine's own: a run, a stop and a jump measure the same in both physics, up to 3 cm apart. It climbs and goes down stairs with the feet on the ground, pushes light things at their own pace and heavy ones slowly.

**Animation**
- **Morphs**: the expressions of a model's face are read from `.gltf`, `.glb` and `.fbx`, shown as sliders in the Inspector, animated in the Timeline and set by scripts (`self.set_morph("Smile", 0.8)`). The *Mouth…* button of a sound in the Timeline makes a mouth follow the recording. *Create > Talking face* is an example.
- **Clips of other files on any body**: a walk downloaded alone goes on another skeleton, with other proportions and names of bones. Mixamo, Biped and Rigify names are known.
- **The Timeline previews without changing anything**: ▶ shows the clip in the Scene, and ⏹ puts everything back.

**Sound**
- **Sounds go along with objects**: an enemy that passes changes side while it growls. The Sound component keeps a fire crackling or a machine humming, and `audio.play` returns a sound that can be changed, asked about and stopped.
- **Echo zones**: a hall and a tunnel sound like what they are.
- **Four channels** (effects, music, voices, ambience), each with its volume in the options of the game and from scripts.

**Several players**
- **Up to four people on one computer**: `input.player(2)` reads what the second one does, and gamepads are shared out. The screen is divided among the cameras of the players, with a HUD for each. *Create > Two players* makes a scene ready to play.

**Fixed**
- FBX files whose Z points the other way, and parts with a negative scale, were lit from the wrong side.
- Rigid parts hung from bones did not follow them, and models with animated parts but no skeleton did not play their clips.
- Skipping a cutscene played all of its remaining sounds and subtitles at once.
- In Rapier, characters floated 2 cm above the ground, walked in jerks (15% slower), climbed loose boxes instead of pushing them, jumped higher or lower with the frame rate, and `on collide` gave the normal of a wall the wrong way round. `self.add_impulse` did nothing to them.
- Sounds played as the game starts are heard from the camera, and not from the middle of the scene.

397 tests of the engine and 45 of the language, the code of the manual included.

## New in 0.28.0-beta

**The picture**
- **Shadows of the sun are sharp at your feet and still there at 100 m** (up to 300 m, in the Light): four maps instead of one. Leaves and fences cast shadows with their holes, and glass a lighter one.
- **Up to 256 lamps light a view** (they were the 16 nearest): torches no longer go out as you walk. Each lamp's shadow gets as much detail as it takes of the picture.
- **Temporal anti-aliasing**: edges, far fences, leaves and small bright things stop flickering, for less than MSAA costs. Graphics settings > Smooth edges has Auto, TAA and MSAA.
- **Decals**: stains, cracks, puddles, signs and bullet holes projected onto what is already there, with its lights and relief. Create > Decal, or a picture dropped with Shift. Scripts leave marks with `fx.mark("hole", hit)`: the walls of Outpost Kestrel keep the bullet holes, and the Warden of Ashen Keep cracks the floor.
- **Glass, water, smoke and flames are drawn in the right order**, closed glass shows its inside, and particles fade little by little where they meet a wall instead of being cut in a line.
- **Every map of a model's materials**: roughness, metal, occlusion and glow of `.gltf`, `.glb`, `.fbx` and `.mtl` files, materials without shading, and pictures moved, turned or scaled over the model. The manual has a section on them.
- The grid of the Scene is endless, with smooth lines at every 1, 10 and 100 m.

**Faster**
- **Copies of a mesh are drawn together**, whatever their places, colours and poses: 5,000 copies of a tree take 2 draw calls.
- Shadows are drawn again only when something in them moves. A picture where nothing moves is only shown again: an editor where nothing moves uses almost no processor. The particles of the scene, which the editor plays, wait while you are in another program.
- With everything drawn by software, on the same scenes: Outpost Kestrel went from 1.34 to 0.43 seconds a picture and Ashen Keep from 0.74 to 0.55. (A graphics card is hundreds of times faster; what it gains was not measured.)

**Fixed**
- **The relief of models made in Blender, and of glTF in general, was upside down**: bumps looked like dents lit from below. Relief maps of the DirectX kind are known by their names (`_DX`, `DirectX`). Projects started from the examples keep their look.
- A mirrored object (negative scale) was black. The outline of what is selected vanished in front of anything farther.
- Skeletons of more than 64 joints were moved by the processor; now up to 1,024 are moved by the graphics card.
- The program did not open on computers whose window cannot have several samples in each pixel (some virtual machines and remote desktops), unless `CRYO_MSAA=0` was set. It no longer asks the window for them.
- Materials without shading that let things show through were invisible with effects on, and solid without them.
- Far fences vanished and far leaves got dark, also in the `.dds` files made by the editor: compress those textures again.

For who works on the engine: the renderer is in `render/`, and tests draw real pictures without a window (`CRYO_TEST_GL=1` makes a missing OpenGL a failure).

308 tests of the engine and 45 of the language, the code of the manual included.

## New in 0.27.0-beta

**The script editor**
- **Suggestions while you type**, each with its help: functions, what `self`, `scene`, `input` and every other thing has, your own fields, functions and states, and inside quotes the objects, tags, keys, sounds and files of the project. Inside parentheses it shows what the function expects.
- **Find and replace** in the script (Ctrl+F, Ctrl+H) and in every script of the project (Ctrl+Shift+F); go to a line (Ctrl+G); **go to where something was declared** (F12 or Ctrl + click) and back (Alt+←).
- Several scripts open, each in its tab. Enter and Tab keep the indentation, brackets close by themselves, Ctrl+/ comments. Rest the pointer on a name to read what it is.
- **Breakpoints stay with their lines** when you write above them, and can have a **condition** (right-click the number): `health < 20`.
- A script changed by another program is taken by the editor, or asked about when there is work here that was not saved.

**The Cryo language**
- **From 2.5 to 8 times faster** in four small measurements.
- **`use "scripts/Name.cryo"`** brings the fields, functions and events of another file, so scripts stop repeating the same functions. Ashen Keep's fighters do it now.
- **Saving a script during Play changes the running game**: objects go on from where they were, with the values they had.
- `on destroy()`, `world_position`, `world_forward`, `world_right`, `world_up`.
- Mistakes that are certain (a name, a member or a function that does not exist, a wrong number of values) are told while you type and when the game starts, not only when the game gets there; they say what you may have meant.
- **Errors in Portuguese** when the editor is in Portuguese, in scripts and everywhere else, `cryo --help` included.

**Fixed**
- A double click on a folder in Content also opened, or placed in the scene, whatever was under the pointer inside of it.
- The trooper of Outpost Kestrel stopped working with "Invert look" on.
- Some symbols of the interface were drawn as an empty square.

244 tests of the engine and 45 of the language, the code of the manual included.

## New in 0.26.0-beta

- **Several objects at once**: Ctrl or Shift + click, or a box dragged in the Scene. Move, rotate, scale, duplicate, delete, parent and group (Ctrl+G) work on all of them; the Inspector changes on all only what you change. Edit > Align, Distribute and Drop to the floor (End).
- **Snap** (toolbar): objects move by 0.5 m, 15° and 0.1 of scale; the steps can be changed, and Ctrl while dragging does the opposite.
- **Unsaved work is kept**: a copy every two minutes, and when Play starts. After a crash or a power cut the editor offers it back: scene, prefabs, script and the mesh being modelled.
- **Undo** keeps only what each step changed (500 steps instead of 200, in a fraction of the memory), says what it will undo ("Undo: Move Crate"), and goes back several steps at once in Edit > History.
- **Prefabs open by themselves**: double-click one in Content, or Edit prefab in the Inspector. Saving updates every copy. Now a prefab is placed by dragging it to the Scene, as models can be; pictures and scripts are dragged onto an object.
- **Project settings** (File menu, kept in `project.json`): title, version, author, icon and the scene the game starts with, whatever scene is open when you export.
- Exported programs have **the game's icon** and version on Windows and macOS.
- **Command line**: `cryo MyGame --export folder [--runtime program]` exports without a window; `cryo MyGame --check` plays the game by itself and fails on an error or a black screen.
- Scenes, prefabs and saved games say the version of their format. Those of 0.25 and before open as always; files of a newer Cryo are refused with a message instead of losing what this one does not know. Scenes merged by hand (repeated ids, missing parents) are put right when opened.
- Shortcuts are no longer lost when the computer is slow and Ctrl is let go within the same frame.
- For who works on the engine: the CI plays and exports the three examples in a window, starts an exported game on Windows and macOS, and walks at random through the editor every night (`scripts/check-examples.sh`, `scripts/random-walks.sh`).

191 tests of the engine and 33 of the language.

## Fixed after 0.25.0-beta (part of 0.26)

The whole engine was read and tested. What changes for you:

**Your files**
- Exporting to a folder next to the project could delete the project: it cannot any more. Only an earlier export of a game is replaced.
- Closing the editor, or opening something else, asks about unsaved scenes and scripts.
- A scene that cannot be read is reported and never overwritten; damaged settings, saves, menus and HUD files are kept as `<file>.broken`. Files are written whole or not at all.
- Exported games keep saves, controls and options under their own title. Saves of games exported before this are not picked up.

**Cryo language**
- `goto` inside a function ends the event at once, also in the middle of an expression.
- Deep nesting and recursion give an error with a line number instead of closing the program, on Windows too. Texts and lists have limits in every function.
- `-2 ** 2` is -4 and `not a == b` is `not (a == b)`: check scripts that relied on the old reading.
- `1e5`, keywords as member names (`doors.in`), events with more parameters than are sent (`nil`), and messages for `!`, `&&`, `||`, `++` that say what to write.
- `a[i()].x += 1` calls `i()` once. An event that fails after a breakpoint still shows its steps.
- Between 7% and 43% faster in four small measurements.

**Scripts in the game**
- `look_at` and `distance_to` use world positions for entities with a parent.
- `start` always runs before messages sent to a new entity; messages sent while others are delivered go on in the next frame instead of being lost.
- Something destroyed takes part in no more contacts: a coin touched by two objects at once counts once.
- `nan` and infinite numbers are refused with an error. `time.scale = 0` stops physics and contacts.
- `shift`, `ctrl` and `alt` have press and release events; losing the window releases every key.

**Physics, navigation, animation**
- Rapier: bodies no longer freeze (or the game stop) when scripts cast rays; characters fall after hitting a ceiling; off-centre bodies turn about their middle; joined bodies do not push each other.
- Classic: static models are placed once instead of for every ray and step.
- Agents sent to a floor right above or below walk there by the ramp instead of stopping under it; mesh colliders block navigation. A mix whose range is upside down works. Renaming an Animator parameter keeps its conditions.
- The first-person player walks where the camera looks when its body was turned in the editor (new projects; copy `FirstPerson.cryo` into older ones).

**Editor**
- Joints in copies and prefabs hold the copy's own parts; parts gained by a nested prefab are neither lost nor doubled.
- Number fields accept `1,5`; the Inspector and the Timeline fit a 1280-pixel window; lists in the menu and RPG editors keep commas and spaces while typing.
- `.mtl` names with spaces, `bump`/`norm` maps and other encodings; 16-bit textures and the transparency rules of glTF; upper-case extensions.
- Opening a folder that has files but no scene adds a blank scene, not the example game. Colours and materials changed in Edit Mesh can be undone.
- Black specks, small objects missing in orthographic views, and the game's music staying silent after the main menu.

169 tests of the engine (120 before) and 33 of the language (20 before). The whole interface now runs in tests without a window, with random clicks and keys.

## New in 0.25.0-beta

- **Linked prefabs**: Save as prefab makes the entity a linked copy (blue in the Hierarchy). Change a copy and **Apply to prefab**: every copy in every scene changes. What a copy changed by itself is an **override**, listed in the Inspector per value ("Light › colour") and kept when the prefab changes; ↺ reverts one value, **Revert all** the whole copy, **Unpack** cuts the link. Parts deleted from a copy stay deleted, parts added to the prefab appear in every copy, and a copy's position and rotation are its own.
- **Prefab variants**: Create variant saves a prefab based on another with the copy's changes; changes to the base reach it except what it changed.
- **Nested prefabs**: a prefab can hold copies of other prefabs, which follow their own prefab. Prefabs edited outside the editor are noticed within a second. `scene.spawn_prefab` places nested prefabs and variants up to date.
- **FBX import** (via the ufbx library): binary and text FBX from Blender, Maya, 3ds Max and Mixamo, with materials, embedded or external textures, skeletons, skin weights and every animation take; converted to Y up and metres.
- **Compressed textures**: textures are kept on the graphics card as BC1/BC3 (colour) and BC5 (normal maps), compressed once and cached in `.cryo/textures`: Ashen Keep's textures use 45 MB instead of 240 MB. `.dds` and `.ktx2` files (BC1/3/4/5/7, KTX2 plain or Zstandard) load as they are; right-click a picture in Content to write a `.dds`. The Profiler shows texture memory.
- Tests: copies following a changed prefab while keeping overrides, new and deleted parts, Apply, a variant following its base, nested prefabs, a prefab that contains itself refused; an FBX skinned model with its material and take bending the right way; compression with mip levels, DDS, KTX2 (plain and Zstandard) and the cache.

## From 0.24.0-beta

Script debugger with breakpoints and recorded steps, and the Profiler.

## Details of 0.24.0-beta

- **Script debugger**: click a line number in the script editor to set a breakpoint. When Play reaches it the game stops and the Debugger opens on that line with every statement from there to the end of the event recorded: step forward and back (F10), see local variables, the script's fields (changes highlighted) and the functions being run, then Continue (F5).
- **Profiler** (Window > Profiler, F4): stacked bars of the last 300 frames for scripts, physics, animation, navigation, particles and drawing, against the 60 and 30 FPS lines; averages, graphics-card time (measured with timer queries), objects and triangles drawn, and the ten slowest scripts.
- Tests: a breakpoint recording each step with its variables, the game stopping at a breakpoint in the platformer and going on, the profiler's frames and per-script times.

## From 0.23.0-beta

Rapier physics (stable stacks, character controller, joints, CCD) and collision layers.

## Details of 0.23.0-beta

- **Rapier physics**: Scene settings > Physics chooses Classic (Cryo's own, kept for existing scenes and the example games) or Rapier, the open-source physics engine (new scenes use it). Same components and script calls; stacks of boxes stand still, bodies settle without trembling.
- **Character controller** (Rapier): climbs steps up to 45 cm, walks slopes up to 46°, sticks to the ground going down, slides along walls; scripts keep setting `velocity` and reading `grounded`.
- **Fast moving (CCD)** (Rapier): a 400 m/s shot stops at a 5 cm wall.
- **Joints** (Rapier): Hinge with angle limits, Ball, Fixed, Spring and Rope, to another body or to the world.
- **Collision layers** (both physics): 16 layers, each body chooses which it collides with.
- Frostpeak Isles was played on Rapier by the test bot (walking, jumping, standing on the islands).
- Tests: a stack of 8 boxes, a door on a hinge, CCD against a thin wall, the character climbing a step, layers letting a body through a wall, the platformer on Rapier.

## From 0.22.0-beta

Navigation baked from the level with Nav Agents, root motion and 2D mixes.

## Details of 0.22.0-beta

- **Navigation**: Scene settings > Navigation bakes where characters can walk from every static collider (boxes, spheres, mesh colliders, terrains), following slopes, steps and floors above floors, keeping the agent's radius from walls and leaving out specks too small to stand on; **Bake and show** draws it in the Scene. Ashen Keep bakes in under a second (425 000 spots).
- **Nav Agent** component: walks to a goal over the baked area, finds a new path when a chased target moves, steers around other agents (two agents cross a narrow gap head-on without touching), slows down at the goal and turns to face its way. Scripts: `move_to(point)`, `chase(entity)`, `stop_moving()`, `moving`, `nav_blocked`, `on arrived()`; `scene.path(a, b)` uses the baked area (Ashen Keep's enemies now path with it).
- **Root motion**: a clip that carries the character (lunge, roll, death fall) moves the entity, or its first parent with Physics (as velocity, so it still collides), and the model stays over it.
- **2D mixes** in the Animator: clips placed on a plane of two parameters (walking in 8 directions, aiming), weighted by distance and playing in step, with a small map of the points in the state's panel.
- Tests: baking (floor, walls, crates, raised platforms), paths through a gap, unreachable steps, two agents crossing, root motion of the knight's Die clip, looping clips without travel, 2D weights, a 2D state driven by parameters, Ashen Keep's bake.

## From 0.21.0-beta

Modelling (edge mode, loop cut, bevel, mirror, booleans, materials, UV) and animation (mixing, layers, Animator, IK, Timeline curves).

## Details of 0.21.0-beta

**Modelling (Edit Mesh)**
- **Edge mode** (key 2, beside Vertex 1 and Face 3): pick edges, select a whole **edge loop** or **ring**.
- **Loop cut** (L): splits the ring of quads around an edge with 1 to 9 new edge loops, evenly or slid towards one side.
- **Bevel** (B): rounds the selected edges with a width; corners where several bevelled edges meet are capped, and the solid stays closed.
- **Several materials per mesh**: a list of materials (colour, texture, roughness, metal, glow) and "Give to selected faces". Saved as `.obj` + `.mtl`, with a `.cryomesh` file next to it that keeps everything exactly.
- **Texture projection (UV)** on the selected faces: Auto (box), Planar, Cylinder, Sphere or Per face, a size in metres per repeat, and buttons to move, rotate and scale the texture.
- **Mirror** X / Y / Z: model one half and see the other mirrored live (vertices on the middle are welded), then Apply.
- **Booleans** with another object of the scene (a primitive, another `.obj` or any model): Union, Subtract, Intersect. The other object is hidden afterwards.

**Animation**
- **Mix two clips** (walk and run) by an amount; both play in step whatever their lengths.
- **Layers**: clips played over the main one, on the whole body or only on a branch of the skeleton (an attack on the arms while the legs keep running), replacing or adding to the pose, with weights that fade.
- **Animator** (state machine): states with a clip (or a mix of two by a parameter), transitions with conditions on numbers, yes/no and triggers, waiting for part of the clip, and a cross-fade time; an "Any state". A graph window to arrange states, draw transitions and watch the playing state live; "Create from the clips" builds a ready graph (Idle, Move by speed, Attack, Hit, Die). Save and load as `animators/*.cryoanim`.
- **Inverse kinematics**: feet planted on slopes and steps (the hips drop for the lower foot), the head turning towards a target (with a limit), hands reaching for points. Bones are found by name or chosen in the Inspector.
- **Timeline**: a **Curves** view (drag keys in time and value, shape a key's stretch with two handles: the new Curve ease), copy and paste keys (Ctrl+C / Ctrl+V, Shift+click picks several, paste onto another object), "+ All" keys position, rotation and scale at once, and the **path of the selected object** is drawn in the Scene with a dot every tenth of a second.
- New script calls on a rigged model: `blend_with(clip, amount)`, `layer(clip, weight, bone)`, `set_param(name, value)`, `trigger(name)`, `param(name)`, `anim_state`, `ik_look(target)`, `ik_reach("left" | "right", point)`, `foot_ik(on)`.
- **Ashen Keep**: the knight's and the Warden's feet follow the ground, and the Warden's head follows the knight.
- Tests: loop cuts, bevels, booleans (volumes), mirror, materials and UV saving; the walk/run mix, masked layers, the state machine with triggers and exit times, feet on a step, the head limit, a hand reaching; curve handles and copy/paste.

## From 0.20.0-beta

Particle emitters with 13 ready effects, sharper picture on Retina/4K, smoother small textures.

## Details of 0.20.0-beta

- **Particle emitters**: a Particles component for any object, with 13 ready effects in Create > Effect (torch, campfire, smoke, sparks, magic aura, fireflies, snow, rain, embers, dust, steam, portal, fountain). Emission shapes, rate and bursts, speed and life ranges, gravity, drag, spin, following the object, bouncing on the ground, size and colour over life, six sprite shapes drawn in the shader (soft, spark stretched along its motion, billowing smoke, star, ring, flame), smoke lit by the scene, and a flickering light. Effects play in the editor, save as `.cryofx` files, and scripts use `fx.play(...)` and `self.emitting`. New bursts: heal, shock, splash, snow.
- **Sharper picture on Retina and 4K screens**: when the 3D picture is drawn smaller than the screen it is now enlarged with a sharp filter (Catmull-Rom) and a touch of sharpening instead of a blurry stretch; High draws up to 1500 lines (was 1260), new **Ultra** draws every pixel, and Options has **Sharpness** (Auto, 75%, 85%, 100%).
- **Small textures no longer look blocky**: pictures under 512 pixels are enlarged smoothly once when loaded; pixel art (few colours) keeps its hard pixels.
- **Ashen Keep**: torch flames are particles with flickering light, blue motes rise around the shrines, embers drift over the courtyard and dust hangs in the great hall; level-ups glow. **Outpost Kestrel**: the reactor's coolant nodes vent steam until destroyed.
- **Controller**: the skill bar is also on the d-pad (up, right, down, left = 1-4).
- **Tests added**: every bundled sound decodes and is heard through the mix, and the volume sliders work; a bot plays all of Ashen Keep from the gate to the Warden's defeat (real blows, skills, loot, talents, the finisher); emitters and effects in a running game; texture enlarging. Tools for testing without hardware: `CRYO_FAKE_PAD=file` plays a recorded controller, `CRYO_AUDIO_CAPTURE=file.wav` writes what the game plays to a file, and `scripts/play-test.sh` combines them.

## From 0.19.0-beta

RPG systems (inventory, levels, skill bar, talent tree), the HUD editor, free fonts and sounds; Ashen Keep became an action RPG.

## Details of 0.19.0-beta

- **RPG systems** (File > RPG: items, skills, talents…, saved in `rpg.json`): an inventory with stacks and equipment (weapon, armour, trinket), levels and experience with talent points, a skill bar with cooldowns (keys 1-4), and a talent tree with columns, tiers, ranks, requirements and skills it teaches. In-game inventory and talent screens (I and K by default, gamepad too) in the colours and fonts of the game's menus. Scripts: `inventory.*`, `level.*`, `skills.*`, `talents.*`, and events `on level_up`, `on skill`, `on item_used`, `on talent_learned`... The player's progress goes with them to the next level and can be saved.
- **Game HUD editor** (File > Game HUD…, saved in `hud.json`): place texts, bars, the scripts' bars, boss bars, pictures, the skill bar, level and XP, crosshair, minimap and a message feed on nine anchors, drag them in the preview, choose colours, sizes, fonts, shadows and corners. New script calls: `hud.set(key, value, max)`, `hud.message(text)`, `hud.show(id, on)`; texts show values with `{key}`.
- **Free fonts and sounds** in the examples: Cinzel Decorative and Alegreya Sans (Ashen Keep), Orbitron and Rajdhani (Outpost Kestrel), all under the SIL Open Font License; menu clicks, inventory and level-up sounds by Kenney (CC0). Each project gets `CREDITS.txt` and the licences.
- **Ashen Keep becomes an action RPG**: experience and loot from every enemy, the Bone Brute drops the Knight's Blade, the armoury an Iron Hauberk, the first shrine an Ember Ring, the Warden his Cleaver; ten levels; 11 talents in three columns teach Whirlwind, Shield Bash, War Cry, Ember Burst and Second Wind; armour, lifesteal, guard and stamina regeneration change the fight. Its HUD has a minimap, the loot feed, the skill bar and experience.
- Outpost Kestrel has a tactical HUD (health and magazine at the bottom corners, minimap, messages).

## From 0.18.0-beta

Screens of your own, game options, loading screens, confirmations, hints and more menu looks.

## Details of 0.18.0-beta

- **Screens of your own** (Game menus > Screens): level select, difficulty, game over, a codex... each with a title, text, buttons and whether it pauses. Open one with a button ("Open a screen") or from a script: `menu.open("gameover")`, `menu.close()`, `menu.is_open`.
- **Options of your game** (Game menus > Options): on/off, sliders and choices that appear on the in-game Options screen, kept per player. Scripts read them with `option("difficulty", "Normal")` (already set when `on start()` runs) and hear changes with `on option_changed(id, value)`. You can also choose which built-in parts (graphics, frame rate, volume, full screen, controls) the Options screen shows.
- **Loading screen** between levels (Game menus > Loading): text, picture, a random tip, a minimum time and a progress bar.
- **"Are you sure?"** on any button (Quit, Restart and Main menu ask by default); No is highlighted first, and Esc, B or No return to the button that asked.
- **Hints**: a line of text shown while a button is highlighted.
- **More look options**: the project's own .ttf/.otf fonts for the title and texts, capitals, text shadow, fade-in, a slide on the highlighted button, panel colour, sounds for moving and choosing, and a slow turn of the camera behind the main menu.
- **Test from the main menu** button in the Game menus window, and a preview of every tab (main, pause, the selected screen, loading).
- The examples use all of it: Ashen Keep has a Difficulty option (enemies hit harder and have more health on Hard) and loading tips; Outpost Kestrel has mouse sensitivity and invert-look options.
- Usability fixes found by playing the exported games: going back from Options, Credits or a confirmation now lands on the button you came from (it used to jump to the first or last); the Controls window stays above the menus, which wait while it is open; the camera behind the main menu also stays behind Options and Credits opened from it; check boxes are outlined so they show on dark panels.

## From 0.17.0-beta

Main menu and pause menu for games, customisable in File > Game menus…, with an Options screen.

## Details of 0.17.0-beta

- **Main menu for games**: exported games open on a title screen (title, subtitle, logo, background picture or a camera of the level behind, music, corner text) with buttons to start, continue a saved checkpoint, open options, controls and credits, and quit.
- **Customisable menus**: **File > Game menus…** edits the main and pause menus (buttons, their order and actions: start, continue, options, controls, credits, resume, restart, main menu, load a scene, send an event to scripts, quit) and their look (position, colours, sizes, spacing, rounded corners), with a live preview. Saved in `menus.json`.
- **Options screen** inside games: graphics quality, frame-rate limit, volumes, full screen, controls.
- Menus work with the mouse, the keyboard (arrows/WS, Enter, Esc) and the gamepad (d-pad, A, B, Start).
- Both examples have their own menus (Ashen Keep: gold on black over the castle; Outpost Kestrel: cyan, tactical).
- Usability fixes found by playing the exported games: a click or key shorter than one frame was lost (the rifle did not fire on quick clicks when the game ran slowly); several presses in one frame now all count in menus; the HUD, banner and crosshair no longer show through menus.

## From 0.16.0-beta

Gamepads, remappable controls, volume sliders, prefabs and `scene.load`.

## Details of 0.16.0-beta

- **Gamepads**: Xbox, PlayStation, Switch Pro and most other controllers work in every game with no changes. The left stick moves (`input.axis`), the right stick looks like the mouse, buttons are `pad_a`, `pad_b`... and Start opens the pause menu.
- **Remappable controls**: bindings make one name stand for several inputs (by default `space` is also the A button, `mouse_left` the right trigger...). Players change them in **Controls** (pause menu, or Window > Controls and gamepad), kept per game; a project can list its own in `input.json`.
- **Volume**: sliders for everything, music and effects in the pause menu and the Window menu.
- **Prefabs**: right-click > Save as prefab writes an entity and its children to `prefabs/`; double-click places a copy; `scene.spawn_prefab(file, position)` places one while playing, with its scripts running.
- **Several levels**: `scene.load("scenes/Level2.cryoscene")` switches scene while playing.
- Fix: the pause menu of exported games (since 0.12) was never drawn; Esc only paused.
- Linux builds need `libudev-dev` (gamepads).

## From 0.15.0-beta

Video cutscenes, Create > Cutscene with subtitles and fades, faster rendering (lamps per object, shadow caching) and much faster rebuilds.

## Details of 0.15.0-beta

- **Video cutscenes**: **File > Import video…** turns a film into a `.cryovid` in `videos/` that every exported game plays the same way, with its sound. Animated GIFs convert directly; MP4, MOV, WebM, MKV and AVI need ffmpeg on the computer where the game is made; without ffmpeg, a folder of numbered pictures (plus `sound.wav`) works too. Play it with a **Play video** event on the Timeline or `video.play(...)`; the game waits, Enter/Space/Esc skips, `on video_end(file)` follows.
- **Making cutscenes in the engine**: **Create > Cutscene** makes a clip with its own camera at the editor's view, a fade in, a first subtitle and the cut back to the game. New Timeline events **Subtitle** and **Fade**, and `subtitle(text, seconds)` and `fade(amount, seconds)` for scripts. Cutscenes show cinema bars and a "skip" hint.
- **Faster games**: each object is shaded only by the lamps that reach it; shadows of lamps that stay still are redrawn every other frame; shader settings are looked up once instead of hundreds of times a frame.
- **Faster builds**: `cargo build --release` is now incremental (a change to the engine rebuilt in about 29 s here; now about 5 s). Development builds optimise dependencies and keep only line numbers (the debug editor was 400 MB). The shipped build is the new `dist` profile (thin LTO, stripped), used by `scripts/package.sh` and the release workflow.

## From 0.14.0-beta

Frame-rate limit (30, 60, 120, none), render scale on dense screens, smooth terrain texture blending, first check on macOS.

## Details of 0.14.0-beta

- **Frame-rate limit**: 30, 60, 120 or no limit, in **Window > Frame rate limit** and in the pause menu of games (60 by default). "No limit" also turns off the screen's own sync, after a restart.
- **Checked on macOS** (Apple M4, macOS 27): the engine builds, all tests pass and both example games run. The first measurement showed that Retina screens were the bottleneck (2880 x 1760 pixels), which led to the next two changes.
- **Render scale**: on very dense screens the 3D picture is drawn up to 1260 lines high (High), 1080 (Medium) or 900 (Low) and stretched to the window; text and HUD stay sharp. `CRYO_RENDER_SCALE=1` forces full size.
- Ambient occlusion and bounced light are computed at half size (they are soft anyway).
- **Terrain**: the ground and cliff textures now blend smoothly by slope, with the rock's own detail breaking up the edge.
- Outpost Kestrel: the rifle is held a little turned in and rolled, so the hands show more.
- `scripts/check-mac.command` keeps its logs in `target/check` and reports each game's exit code.

## From 0.13.0-beta

High-resolution hands, terrain, screen-space global illumination, levels of detail for animated models, the benchmark.

## Details of 0.13.0-beta

- **High-resolution first-person hands**: about 118,000 triangles, made from code (`tools/make_hands.py`): palm, knuckles, fingernails, fingerless tactical gloves with a knuckle guard, 2048 x 2048 skin and fabric textures. Every finger has three joints and is curled automatically around the rifle's grip and handguard; Idle, Fire and Reload bend each joint.
- **Terrain**: **Create > Terrain** makes ground with hills from a grayscale height map, with a texture for gentle ground and another for steep slopes. Its Mesh collider is a height field, so characters walk its slopes and rays hit it. Ashen Keep now has mounds in the bailey and wooded hills and crags around the castle; Outpost Kestrel sits in a basin of ridges.
- **Global illumination in screen space**: Bounced light now bounces the light of everything on screen (sun, lamps, glowing parts) onto the surfaces around it, instead of the old approximation.
- **Levels of detail for animated models**: rigged models get simpler versions too, which keep their skeleton and move the same way.
- **Measuring performance**: `cryo MyGame --bench` writes `bench-report.txt` (average and 1% low frame rate, median, 95% and 99% frame times, graphics card); F3 shows the frame rate in a game; `scripts/check-mac.command` builds, tests and benchmarks on a Mac.
- Fixes: black squares that could appear near many glowing sparks; a thin pistol grip and a trigger on the rifle.

## From 0.12.0-beta

Glowing and transparent materials, glass windows, levels of detail, pause menu with graphics quality, animated hands.

## Details of 0.12.0-beta

- **Glowing and transparent materials**: emissive colour (MTL `Ke`, glTF `emissiveFactor`) feeds the bloom; transparent materials (MTL `d`/`Tr`, glTF alpha Blend) are drawn after solid objects, far to near, and reflect more at grazing angles. Outpost Kestrel's buildings now have glass windows.
- **Levels of detail**: big models (over 2500 triangles) get two simplified versions automatically; distant objects use them, and tiny far objects are skipped.
- **Bounced light**: lamps and torches add a soft fill to nearby surfaces (Scene settings, Bounced light). An approximation, not full global illumination.
- **Pause menu in games**: Esc pauses and opens Resume, Graphics quality (High, Medium, Low), Full screen and Quit. The quality is saved and also chosen in the editor's Window menu.
- **Animated first-person hands**: the FPS hands are a rigged model with Idle, Fire and Reload clips, driven from the script with `animate`.

## From 0.11.0-beta

PBR materials and normal maps, point-light shadows, particles, path finding, positional sound, saving.

## Details of 0.11.0-beta

- **Physically based materials**: GGX lighting with roughness and metallic per material (MTL `Pr`/`Pm`, glTF metallic-roughness), and **normal maps** (MTL `norm`/`map_Bump`, glTF `normalTexture`), with no tangents needed in the file. Materials without these values keep using the entity's Shininess.
- **Shadows from point lights**: torches and lamps now cast shadows too (a cube of six views). Together with spotlights they share 16 shadow tiles, given to the lights nearest the camera.
- **Particles**: `fx.burst(position, "sparks")` with sparks, smoke, dust, fire, embers, magic, explosion and blood, optional count, colour and direction. Glowing particles feed the bloom.
- **Path finding**: `scene.path(from, to)` returns the corners of a walkable way around walls and crates.
- **Positional sound**: `audio.play_at(file, position)` gets quieter with distance from the camera.
- **Saving**: `save.set`, `save.get`, `save.has`, `save.remove`, `save.clear` keep values between sessions.
- **Examples**: every surface has a normal map and its own finish; bullet impacts, explosions, sword hits, torch embers and magic use particles; enemies in Ashen Keep walk around obstacles; the rifle sways with the mouse and bobs with each step; both games remember a record (best time, victories).

## From 0.10.0-beta

Post-processing (bloom, ambient occlusion, screen-space reflections), spotlight shadows, 1024 textures, hands in the first-person view.

## Details of 0.10.0-beta

- **Post-processing**, turned on per scene (Scene settings): **bloom** (glow around lights and glowing objects), **ambient occlusion** (shading in creases, corners and under objects), and **screen-space reflections** (glossy floors and metal reflect what is on screen). The scene is drawn into an off-screen HDR image with its own multisampling, then a filmic tone curve, a soft vignette and dithering finish the picture. `CRYO_POST=0` turns it off for very old graphics cards.
- **Spotlight shadows**: the four spotlights nearest the camera cast shadows, besides the sun or moon.
- **High-resolution textures**: the example games' surfaces are now 1024 x 1024 (JPEG), with anisotropic filtering so floors stay sharp at a distance.
- **Hands in the first-person view**: Outpost Kestrel shows gloved hands and sleeves holding the rifle; they follow recoil and reloading.
- OBJ materials with a tinted or dark diffuse colour now tint their texture (containers, banners and gloves show their real colours).
- Outpost Kestrel's lamps and ceiling lights are now spotlights that cast shadows; both example games use the new effects.

## From 0.9.0-beta

Sky reflections with Fresnel and the filmic tone curve, the rounded rifle, camera collision in Ashen Keep.

## Details of 0.9.0-beta

- **More lifelike lighting** (in scenes with Relief on): glossy surfaces mirror the sky, most strongly at grazing angles; the texture decides how polished each spot is; and a filmic tone curve gives deeper shadows and softer highlights.
- **Outpost Kestrel**: a rifle with rounded parts instead of blocks, a reload movement, floors that catch the lamps, and drones that keep clear of each other.
- **Ashen Keep**: the camera no longer passes through walls, and the loose rocks are shaded correctly.

## From 0.8.0-beta

The Outpost Kestrel example, raycasts, relief lighting and the crosshair.

## Details of 0.8.0-beta

- **Outpost Kestrel**, a third example game: a first-person shooter with one complete level (yard, warehouse, reactor room), an automatic rifle with recoil and reloading, two kinds of security drones that hunt by line of sight, pickups, doors that open as sectors are cleared and a reactor to shut down. File > New example: Outpost Kestrel.
- **Raycasts**: `scene.raycast(origin, direction, distance, ignore)` returns the first solid thing along a ray.
- **Relief lighting**: a scene setting that makes textures bump the light, without normal maps. Ashen Keep uses it too.
- `crosshair(true)` draws an aiming mark.

## From 0.7.0-beta

The dark fantasy art pass of Ashen Keep.

## Details of 0.7.0-beta

- **Ashen Keep, dark fantasy art pass** (original designs): a cold, overcast evening with thicker fog; a worn knight with uneven pauldrons, a cowl and a torn cloak; hunched skeletons of differing heights in rusted gear; rust on all metal; dry grass, slate roofs, ruined walls and rubble in the bailey.

## From 0.6.0-beta

Skinning on the graphics card, view culling, faster physics, and the more detailed Ashen Keep models.

## Details of 0.6.0-beta

- **Skinning on the graphics card**: rigged models are posed by the vertex shader instead of the processor, so animated characters cost almost nothing per frame and can be far more detailed. Skeletons with more than 64 joints still use the processor.
- **View culling**: objects outside the camera's view are not drawn, and distant ones do not cast shadows.
- **Faster physics**: a broad phase skips pairs of bodies that are nowhere near each other (a scene with 440 bodies went from 2.6 ms to 1.2 ms per frame in our test).
- **Ashen Keep, redone models**: the knight, the Warden and the skeletons now have about 6 to 10 thousand triangles each (they had under 2 thousand), smooth skin weights at the joints, real anatomy for the skeletons (ribcage, spine, pelvis, skull with jaw and teeth, finger bones) and layered plate armour over mail. Characters and scenery use generated textures for steel, mail, cloth, leather, bone, stone, cobbles and wood, with relief painted into the colour.

## From 0.5.0-beta

The Ashen Keep example game, HUD bars and banners, distance fog.

## From 0.4.0-beta

Quick time events, global events and tags, maps, `match` and state machines in the language, the first-person player, skeletal animation, mesh colliders, bodies that rotate, export for another system.

## Known limits

They are listed in the [documentation](https://victor-477.github.io/Cryo-Gen/#limits).
