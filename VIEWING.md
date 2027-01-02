# Viewing trains and routes

The `viewer` crate in `tsc-engine` shows either a single 3D model (a train, wagon, building…) or a whole route, with the game's cameras.

## Run it

From `tsc-engine/`:

```bash
cargo run --release -p viewer -- <THING> [options]
```

Use `--release`; debug builds are slow on big routes.

`<THING>` is either:

| To see | Give it | Example |
|---|---|---|
| A train / vehicle / any model | path to a `.GeoPcDx` file | `.../Assets/DTG/Class91Pack02/...GeoPcDx` |
| A route | path to the route folder | `.../Content/Routes/00000001-0000-0000-0000-000000000000` |

Game install: `~/.local/share/Steam/steamapps/common/RailWorks`

## Examples

```bash
RW=~/.local/share/Steam/steamapps/common/RailWorks

# A route (use 00000001-… — it has working assets; see notes below)
cargo run --release -p viewer -- $RW/Content/Routes/00000001-0000-0000-0000-000000000000

# A route, 8 km view distance, starting at a chosen spot
cargo run --release -p viewer -- $RW/Content/Routes/00000001-0000-0000-0000-000000000000 --distance 8 --camera 0,20,0,90,-10

# A model (find one under $RW/Assets/<Provider>/<Pack>/...)
cargo run --release -p viewer -- "$RW/Assets/DTG/SomePack/RailVehicles/Diesel/Thing/Engine/Thing.GeoPcDx"

# Save a PNG instead of opening a window
cargo run --release -p viewer -- <THING> --screenshot out.png
```

Find vehicle models with (scoped to the Assets folder, not the whole disk):

```bash
find $RW/Assets/DTG -iname '*.GeoPcDx' | grep -i RailVehicles | head
```

## The game's own menus (proof of concept)

See [tsc-engine/menu-ui](tsc-engine/menu-ui/README.md). The viewer also takes `--clock HH:MM` with
`--consist`, to start at another time of day than the scenario's.

## Driving a train from a menu

Open a route with no `--loco`: a menu appears. Up/Down choose, Enter goes on, Backspace goes back. Pick a scenario and a start:
either the scenario's own train, which runs the scenario's script, or a spawn point,
then a ready-made train from any installed pack (steam is left out). The train stands at the start; drive with the keys listed under
Controls. Escape, then "Change route or train", opens it again. To skip it:

```bash
cargo run --release -p viewer -- $RW/Content/Routes/00000001-0000-0000-0000-000000000000 \
  --consist $RW/Assets/DTG/Class375Pack01/PreLoad/Cl375_SEGrey3rd_9.bin --scenario 2ab306d7 --spawn 0
```

Without `--consist`, `--scenario` drives the train the scenario has placed. Its messages pop up over the drive
(**Enter** or the button closes one), and the next stop is shown top left:

```bash
cargo run --release -p viewer -- $RW/Content/Routes/00000029-0000-0000-0000-000000002014 --scenario 4e9b5913
```

## The HUD

A driven train has a HUD, ours or the game's. **F4** shows or hides the full
HUD, **F3** the minimal one, and **F5** (with the HUD off) a debug panel. `--hud full|minimal|off` picks the
one to start with. The left mouse button drags its levers and clicks its
buttons.

"HUD style: Classic" on the settings page shows the game's own layouts (`Dialogs/HUD/*.dlg`), which differ for diesels, electrics and
trains with one lever for power and brake. To take a picture of them: `CLASSIC_HUD=1` with `--screenshot` (and `--size 1920x1080`). The camera button there saves a
picture in `~/.local/share/opentrainsim/screenshots`.

### Gamepad

| Input | Does |
|---|---|
| Right / left trigger | brake / power up |
| Right / left shoulder | brake / power down |
| Left stick | up and down: reverser; to a side: next HUD; pressed: horn |
| Right stick | looks round |
| D-pad | up and down: gears; left: wipers; right: the next brake to work |
| A, X, Y | answers the warning, list of tasks, next camera |
| B | closes a message |
| Start, Back | pause, map |

## Options

| Option | Meaning |
|---|---|
| `--camera X,Y,Z,YAW,PITCH` | Start position (metres) and look direction (degrees). On a route, Y is height above ground. |
| `--distance KM` | How far to draw on a route (default 4, max 30). |
| `--antialiasing LEVEL` | The game's levels: 0 off, 1 FXAA, 2 / 3 FXAA with 4x / 8x MSAA, 4 to 11 FXAA with SSAA (1x2, 2x1, 2x2, 2x3, 3x2, 3x3, 2x4, 4x2). Without it, the settings page (2 at first). |
| `--ambient-occlusion LEVEL` | How surfaces near each other keep ambient light off: 0 off, 1 low, 2 medium, 3 high. Without it, the settings page (off at first, as in the game). |
| `--shadows LEVEL` | Shadows of the sun and the moon: 0 off, 1 to 5 the game's levels from the lowest. Without it, the settings page (3 at first). `--forward-lighting` has none. |
| `--forward-lighting` | On a route: light as the game does without Deferred Mode: a back fill and a light from below as well, and no lamps. |
| `--textures PIXELS` | The most pixels along a side of a texture. Without it, the settings page (full at first). At 512 the ground's pictures are halved too. |
| `--gpu-memory MB` | Draw less when more than this much GPU memory is used. Without it, that happens when the GPU is nearly full. |
| `--measure SECONDS` | Drive without a window and print GPU memory, frame times and a fingerprint of the trains. It stays the same unless the simulation has changed, so run it before and after a change that should only make things faster. With `--fly M/S` the camera leaves the train. The picture is 1920x1080 unless `--size` says otherwise. |
| `-SetFOV=DEGREES` | The game's own field of view switch, more than 0 and less than 180. The angle is for a 4:3 screen and grows on wider ones (75 gives 87.5 at 16:9), as in the game. Without it, the "Field of view" of the Settings page, which works the same way; its Default is 75 degrees across on every screen. |
| `--hide NODE[,NODE...]` | Hide named nodes of a model, and everything attached to them. |
| `--anim FILE.ban[@SECONDS]` | Pose a model as this animation is SECONDS in (default 0); repeat for several. |
| `--set CONTROL=VALUE` | Set a vehicle control before the first frame (e.g. `DoorsOpenCloseLeft=1`); repeat for several. |
| `--view NAME` | The camera to start with: `cab`, `front`, `headout`, `rear`, `trackside`, `passenger`, `coupling`, `yard`, `free`. A driven train starts in the cab. |
| `--time SECONDS` | Start animated textures this far in. |
| `--screenshot FILE.png` | Render one picture and exit (no window). |
| `-h`, `--help` | Show usage. |

## Controls

Camera keys are the game's (`tsc-spec/specs/camera-input.md`). Hold the **right mouse button** to look round; the
**wheel** zooms; **Shift** is faster.

| Key | Camera | Arrows |
|---|---|---|
| 1 | Cab | Up / Down zoom, Left / Right go round the seat, window and any other positions the cab has |
| 2 | Outside, on the front | Up / Down nearer / further, Left / Right turn; with Control, tilt and change vehicle |
| 3 | Outside, on the rear | As 2 |
| Shift+2 | Head out of the window | Left / Right change side, Up look forwards, Down look back |
| 4 | Beside the track | None |
| 5 | Passenger | As the cab; Control with Left / Right moves to another carriage |
| 6 | Coupling | Left / Right / Up pick the side, Down zooms away; with Control, step along the train |
| 7 | Overhead | Up / Down height |
| 8 | Free | Fly; with Control, Up / Down rise and sink |

A camera the train has nothing for (no passenger view, say) does nothing. A model on its own has only the free camera.

- **Driving:** the keys of the train's own input mapper (below).
- **Points:** G switches the next points ahead of the train, Shift+G the next behind it.
- **Route map:** 9 opens and closes it, over the drive, which goes on. Drag to move it; the wheel or the bar zooms. A click
  on a round points marker switches the points (in free roam all have one, elsewhere those worked by hand), a click on a
  task goes there, Control and a click goes to that place. A right click, Back or F5 closes it. `--ui map` with
  `--screenshot` takes a picture of it, and `MAP_ZOOM=-5` turns the wheel five notches back first.
- **Task list:** F1 opens and closes the briefing and the list of stops with their times, over the drive. A click on a stop
  shows it on the card at the top until it is done or the list is closed. The window follows the HUD style,
  classic or modern. The buttons on the right load passengers, couple, uncouple, ask to pass a signal at danger and
  switch points. `--ui tasks` with `--screenshot` takes a picture of it.
- **Other trains:** a scenario's other trains stand on the route. They don't move by themselves yet.
- **Coupling:** drive up to a train gently (under 6 mph). Automatic couplings join on contact; for others press **Ctrl+Shift+C**, the Couple
  button of F1, or click the coupling from an outside camera. To uncouple, click the joint between two vehicles, or press the
  Uncouple button and click between two vehicles on the HUD's train. "Couple by hand types on contact" and "Couple any types" are on the
  Settings page. Hitting a train at 15 mph or more is a derailment, and fails the scenario.
- **Signals:** they run while a train is on the route; Tab asks to pass the next one at danger, Ctrl+Tab the one behind the train. You are told whether you may: not if
  another train or points set against you are in the way. For two minutes, passing that signal then costs nothing and its TPWS does not brake.
- **Your way:** in a scenario the points ahead are set for your stops, once a second; those worked by hand are left to you. If you leave the way
  you have a minute to come back where the scenario asks for it. In free roam only points you come to from behind are set.
- **Saving:** F2, or "Save" on the pause page, saves a scenario. "Resume saved" on the scenario's page or `--resume` goes on from there.
- **Markers:** platform, destination and siding markers on the line ahead show by name on the strip above the bar, platforms with a station roof, as on the game's track profile.
- **Doors:** T opens the doors on the side of the platform the train stands at, or shuts them if they are open. A vehicle's own door keys (the Class 365's U and O) only release or move the door leaves.
- **Level crossings:** they close and open for the train. The half barriers ring their bell within 50 m, and the motor sounds the first time they lower; the gated crossing has no sound of its own.
- **Sounds by the line:** ambience, factories, rivers, bells and working machines are heard while you drive (not from a route viewed without a train). Stations only within 10 m, as their files say.
- **Esc**: pause. **Ctrl+Q**: quit. **F11**: full screen.

## Notes

- **GPU memory** is in the F5 view (with the HUD off). When the GPU is nearly full, the console says
  so and the view gets shorter in steps, down to 1 km, and newly loaded textures smaller. It comes
  back after about a minute with room to spare. Trains run the same all the while.
- Test scenery on route `00000001-0000-0000-0000-000000000000`. Liverpool–Manchester has no assets, and ECML models come out scrambled.
- Prefer diesel/electric vehicles; steam locos aren't supported yet.
- `--train MODEL.GeoPcDx --speed M/S` runs a model along the track at a fixed speed.
- **Driving (E09):** add `--loco VEHICLE.bin`, the vehicle's blueprint (electric and diesel-electric engines). Mass, resistance and the engine curve come from it. The levers come from the vehicle's own blueprint (`controls` crate): you drive at Expert, and the keys come from the vehicle's own input mapper (its `ExpertRemapper`, found in an `InputMappers` folder beside the vehicle or in `Kuju/RailSimulatorCore`), as in the game: for example A/D move the throttle and brake, W/S the reverser, `,` / `.` the dynamic brake, Backspace the emergency brake; the start-up prints which mapper it loaded. The keys drive whichever camera is in use. In the cab, point at a lever or switch to see its name, left-click buttons and switches, left-drag levers. The window title shows mph, throttle and effort. `--throttle 1 --time 30 --screenshot out.png` runs 30 s headless and prints the same line. Example (scrambled add-on models load: the pack key is found from the file's path):
  ```bash
  RW=~/.local/share/Steam/steamapps/common/RailWorks
  V=$RW/Assets/DTG/Class375Pack01/RailVehicles/Electric/Class375
  cargo run --release -p viewer -- $RW/Content/Routes/00000001-0000-0000-0000-000000000000 \
    --train $V/SE-Grey/375_DMOC.GeoPcDx \
    --loco $V/SE-Grey/Class375_DMOC.bin
  ```
- **Control panel:** the window also serves a page at <http://localhost:8787/> (`--panel PORT` to move it, `--panel 0` to turn it off; local machine only). It shows speed, effort, acceleration, frame rate, throttle, reverser, camera and camera position live; it controls nothing. The page is `tsc-engine/crates/viewer/src/panel.html`, plain HTML with no build step.
- `cargo run -p world --example dump -- FILE` prints any SERZ file (`.bin` or XML) as a tree, for finding field names.
- Run `cargo run -p viewer -- --help` for the current option list; it's the source of truth (`tsc-engine/crates/viewer/src/args.rs`).

- **Track profile (HUD):** the line ahead is the route's height profile, as in the game's `cTrackProfile`: near-white line, zoom steps of 800/1200/1800/3000 m by speed (0/5/10/20 m/s, one up if the train would not fit). A marker's stretch is drawn over it in its colour: platform green, siding yellow, destination orange. HUD scale is 1 at 1080p.
