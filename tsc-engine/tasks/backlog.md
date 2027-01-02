# Backlog

- Junctions: traverser / turntable / road pattern entry lists not decoded;
  no run over a real junction on route `00000001…`
- Junction rails 1:1: turnouts, crossings, 3-ways and slips lay the original's pieces and blades. Blades,
  3-ways and slips not compared with a picture from the running game (double slip 261 is just north of the Oxford start; see
  `tsc-spec/tools/drive/README.md`). Rails look blue in the
  viewer: not found yet (rail material is plain `LoftTexDiff`, no reflection).
- A scenario's own plain track values (bin-scenario.md, `SimpleValuePropertyReplacement`) count for driving, traffic, signals
  and the map; the drawn track sections and the numbers on speed signs still come from the route alone (`route/source.rs`)
- Track drawing: third rail runs through junctions unchanged; not yet
  compared with the running game; no point levers or motors beside the track
- Animation: coupling animations, look at animated scenery and cab clips
- Cameras (camera-input.md): missing are derailment and untethered cameras (spec says nothing about what they do), and the
  scenery lift of the outside camera (query not read)
- Trains: `MaximumConsistLength` / power filtering (Q24), destinations, `ValidBuildAndDriveRoutes`
- Diesel: start-up, field diverts; the geared model (Class 166) has assumed shift thresholds and gear units, and the flat unit power ignores the RPM curve (Q17, Q31)
- Rendering: no rain on cab glass
- Named shaders (`dev/StandardShaders.shaders`): blended older materials follow their texture stages; solid ones are
  still drawn by name, where the game replaces them by vertex format (shaders.md "Replacement"); animated ones and
  those under a Z sorter keep the named shader. Not compared with the running game
- Cab mouse pick: doesn't read a `cHcSGCollisionNode` collision mesh, which replaces the drawn one. `CollisionRoot` holds
  no node in any of the 153861 readable installed models, loose or in `.ap` (6 unreadable), so what a filled one looks
  like is unknown. Clicks also reach models added right on the vehicle, which the game never tests (made for `tasks/E48.md`).
  `../tsc-spec/specs/cab-input.md` rule 3
- Passenger view: children of children that are only seen from inside are not drawn (`text_geometry`); the cab has them
- Environment (`environment.md`): no lightning or location events. Weather extension blueprints: none installed loose, parser
  untried on a real one. The cloud layers' turn is saved, which the original was not found to do. A chain's own rain look is not blended in (`BlendEventWeather` 0x1809AFFF0 not read)
- Light without Deferred Mode (rule 8, `--forward-lighting` only, not on the settings page): the near ground still takes
  one light (the original's slot count was not traced); highlights, cloud layers and headlight glare as in deferred mode
  (not specified). Not compared with the running game
- Shadows of the sun (`environment.md` rules 49 to 55): not compared with the running game. Open: Q166 to Q169; the time on an
  integrated GPU; they end at 750 m at most; water, smoke and rain take none; grass takes them but throws none
- Lights (`lights.md`): matches the original's falloff, half-angles, night flag, glare, specular and `AnimTexture` (IDA-confirmed). Missing: projected textures (`ProjectedTexture`, scenery
  `ProjectedLight`), shadows, graphics option 37 (glare on or off), the lights of road vehicles and of cars not in the driven
  train's scripts' reach (they stay off until a script activates them), a cap of 256 lamps per frame (the original has none)
- Per-object values saved in scenery tiles beyond position, child matrices and lights: render `DetailLevel` / `Global`,
  decal sizes, `Palette0..2Index` (18 IDA field tables have `Saved`, most render ones; string 0x18121BAB4), one
  unidentified table with `Colour`/`Width`/`Height`/`Fade…Percent` (`Saved` at +0x54, entry 0x18164FC70). Check another route for palettes
- Water (`../tsc-spec/specs/water.md`): the ground and the sky are mirrored, as at the original's level 2. Scenery in the mirror and larger pictures (levels 3 to 5), lamps on the mirrored ground,
  the setting `DetailWater` and its flat look are missing. Rivers that are lofts (`WaterFlow.fx`) and models with
  `WaterScenery.fx` have not been checked
- Holes in the ground (`../tsc-spec/specs/terrain.md`): `Source::height` does not know them, so cameras and lines of sight still
  go by the ground that was cut away
- Ground levels (render `levels.rs`, `ground.wgsl`): the route's baked distant pictures (`Terrain/textures/tile_XX_YY`, atlas of
  8 × 8 blocks of 8192 m; spec terrain.md "Distant terrain texture") and `DistantPatches` meshes are not read, because no installed
  route has them to test with; beyond 1.45 km the ground fades to `DistantTerrainColour`. The quality options (512-texel levels, 2 detail levels) are not offered;
  forward-lit `ModT1Detail` (detail added after lighting) is not used. Look at the ballast and grass close up by hand.
- Planted areas and grass (asset-blocks.md, terrain.md "Flora"): not seen with real data, as no installed route has either. The
  option `DetailProceduralFlora` is not offered
- Route map (`../tsc-spec/specs/route-map.md`): no joystick axes or pad shortcuts (the spec has no rule for them and the
  engine reads no such device). Arial and Verdana are the built-in Liberation Sans. Momentum after a drag is worked out
  in 60ths of a second, so it is the same at any frame rate; the original moves the map its speed each frame (spec 14),
  so it goes further at a low frame rate. Not yet compared with the running game
- Vehicle lights (lights.md rule 2): `CastShadow` shadows missing. Head and tail lights not yet seen lit in the viewer
  (try the HST in `Kuju/RailSimulator/PreLoad/OxfoPadd`, at night)
- Precipitation ramp (silverlining.md, Q101): real frame time capped at 1/15 s, target 0 above the layers (done)
- Game menus: what is left is in `tasks/E43.md`
- `ActivateEntity`: does not switch a vehicle's bogie and coupling sounds
- Signals: one that is also a speed sign (`cSignalComponent::WriteSpeedSignText`) writes nothing; no installed route has
  one. Level crossings: no road traffic; a resumed save does not call `SetState` (Q89)
- GPU memory (`viewer/src/budget.rs`, `gpu-memory`): tried with made-up limits and refusals on an Intel laptop, not on a
  card of its own that is really full. If wgpu cannot even make its copy buffers, it loses the GPU, and the drive with it
- Start of a scenario: some 1200 signal scripts call `ActivateNode` 230 000 times a frame for the first ten frames
  (160 ms each on the laptop). The calls are the scripts' own; only a faster Lua call path would help
- Turntables and traversers (`cTurntablePattern`, `cTraverserPattern`) have a model of their own in `REntity` (bin-route.md) that
  is not drawn; they also turn
- Models along sections (track.md) not yet compared with the running game
- Sound (from E40; `../tsc-spec/specs/sound.md`, `sound-train.md`): not done are derailment, loose wagons (they roll silently), the
  brake, slip, impact and cargo controllers (Q59), feeding `ControlType` (its values are in Q58) and the game's voice allocation and HRTF. Not researched:
  `cAudioTrackState::update` junction flags, the consist sources' proxies and `D`, volume banks. `device.rs` (Windows, macOS) has never been run
- AI trains (from E47; `../tsc-spec/specs/ai-traffic.md`): beyond 1.5 km an AP Class 365's scripts are not loaded, so its head and tail
  lamps all show at once at night. The original has no such limit; loading scripts out to the full view distance could cost frame
  rate on busy routes. Portal starts and picking up the player's train (Q123) only ran by hack, as no installed scenario has them;
  after such a join the player has no controls and cannot save
- Passengers (from E51; `../tsc-spec/specs/passengers.md`): the `show_passengers` command, and people in saved games (platforms fill again)
