# Deliberate differences from the original

Places where the engine behaves differently from Train Simulator Classic on purpose. The specs
describe the original and stay as they are. Add an entry only when the user has agreed to it.

## D01 A stopped train stays still

Agreed: 2026-12-18. Status: implemented in `physics::Consist` (speed set to 0 under 0.05 m/s when friction holds; see Q11).

- **Original:** a stopped train keeps creeping at about 0.001 m/s, brakes on or off, and the
  movement is visible from the free camera. See "Edge cases" in `../tsc-spec/specs/physics.md`.
- **Engine:** when a train is nearly still and its brakes or friction can hold it against every
  other force, set its speed to exactly 0. It stays at 0 until the forces exceed what can hold it.
- **Must still move:** a train on a slope too steep for its brakes and friction, and a train
  starting under light power.
- **Risk:** scripts written for the original never see a speed of exactly 0 once the train has
  run. A test for `speed == 0` can now pass, and a division by speed can now fail. Check the
  installed scripts for both before implementing. If any depend on the creep, report a tiny speed
  to scripts and keep the train itself still.
- **Open:** the speed that counts as "nearly still".

## Sound
- **Software mixer**, not OpenAL (no development files on the build machine). Distance gain, Doppler, panning,
  resampling, the cab's low-pass and the reverb give what the game's `OpenAL64.dll` renders (compared, sound.md). A loop
  fades in over 5 ms, and a cut sound out over 5 ms.
- **Mixing thread:** the frame thread decides what plays and sends the changes to a thread that mixes and plays at the
  pace of the device, so a slow frame is not heard: what sounds goes on as it last was. After 2 s without an
  update (a hidden window, a hang), and while the drive is paused, everything is silent and stays where it is.
- **Panning:** done by our mixer with the gains of the game's own OpenAL Soft 1.20.1 on stereo output
  without HRTF (sound.md, "Output"); the original leaves it to the device, so a player with HRTF or
  surround hears it differently.
- **Voice limit:** 64 by default and configurable; the original has as many as the device gives (up to 256).
- **Loop points** count frames; the original scales by bytes per sample (the same for mono).
- **RIFF chunks** are padded to even sizes; the original does not pad.

## D03 Own front end and HUD

Asked for by the user: 2026-12-21. Status: implemented in `crates/viewer/src/ui` and `dash.rs`.

- **Original:** Flash menus run by Scaleform (menus.md) and a HUD of the game's `.dlg` pictures.
- **Engine:** our own screens, drawn with `render::Overlay`: one setup screen (route, start, train, time,
  season), pause, settings, controls, and a HUD bar. The original's HUD layouts stay as "HUD style:
  Classic". Left out of those: the score, and the crosshair of a gamepad's right stick. A text a little too wide is made up to a tenth smaller before it is cut off. Left out of its track profile: the icons of points, tunnels, whistle boards and stopping points. Without Verdana its texts are in the Arial look-alike, as under Proton. The settings page has a field of view, which the original only has as `-SetFOV`. `menu-ui` runs the game's Flash menus as they are, with an Extras tile and an optional dark theme added; its consist editor saves to our config folder. The master volume works on everything (in the original nothing we found reads it).

## Track drawing

- **Plain turnouts** (two exits, `cTurnoutPattern`) lay the original's rails: blades over the zone
  where the lines part by one to two rail widths, closure rails, inner stock rails starting at the vee
  wall, and flared check rails. Blades are the original's in every kind of junction: hinged at the heel, open by
  one rail width at the tip and tapered over their whole length (0.07 m, `RailWidth`). A move takes the time the track
  rules give.
- **Diamond crossings** (`cCrossingPattern`, four arms) lay the original's 40 pieces: each running rail is
  missing between its two meetings with the other line's rails, and the wing and check rails stand where the
  original puts them. The missing stretches are cut square across the centre line, where the original cuts along
  a plane (a mitre at the acute meetings).
- **3-ways** (`c3WayPattern`) lay the original's pieces and four blades from the three lines' own curves, as the plain
  turnouts do; the missing stretches are cut square across the centre line.
- **Slips** (single and double) lay the original's pieces, worked out from the lines of their ribbons as
  the original does, with its blades. As there, they all lie closed while the slip is set to its main or crossing
  line. A piece whose start plane comes from a crossing that does not exist is left out; a distance to such a crossing
  is 0, where the original uses the last junction's.
- **Other points** (patterns we have no builder for, or lines whose rails do not cross as the pattern's do) have blades worked
  out from the shapes: from the toe until the rail is 0.14 m clear, at most 25 m.
- **G and Shift+G** throw the next points within 2 km ahead of or behind the train; points under it
  stay. Nothing else is checked (no signals, no interlocking).
- **Levels of detail** of swept sections are chosen for squares of 256 m, never less detailed than at
  the section's own distances.
- **Levels of detail of models** go by the game's own rule (geopcdx.md), whose four view distance settings are picked
  by ours in kilometres: under 1, under 2, under 3, and 3 or more for the highest. How far scenery is there is ours too:
  the game keeps 4 by 4 tiles round the camera, or 6 by 6 at the highest.

## Ground levels
- **Per pixel, not per texture.** The original mixes the ground layers into 8 moving textures and draws
  them as levels. We mix per pixel in the shader and then blend levels with the game's fade (terrain.md,
  "Levels"). A level's texels are the pictures at mip `l`, so the look at a given distance matches.
- **Best quality assumed:** 1024-texel levels (32 px/m in the finest), the 3 nearest levels with detail. The
  original's lower qualities (512 texels, 2 detail levels) are not offered.
- **Windows** follow the camera exactly, as in a settled game. The original refills a level in budgeted steps
  while the camera moves, so its ground can be blurrier for a moment.
- **Distant terrain:** beyond 1.45 km the ground fades to the blueprint's `DistantTerrainColour`
  (winter: `WinterDistantTerrainColour`), which is what the original's atlas holds in every slot that
  has no baked picture, and no installed route has any. The route's own baked `tile_XX_YY` pictures and
  `DistantPatches` meshes are not read.
- **Detail phase:** the detail picture is placed by route coordinates; the original's origin differs, so
  the grain is at other places, not other sizes.

## Antialiasing
Agreed: 2026-12-24. The levels, FXAA and supersampling are the original's (`../tsc-spec/specs/antialiasing.md`).

- **MSAA smooths the whole scene.** With TSX on, the original's MSAA only reaches what its forward stage draws, so
  wires and the edges of models stay jagged. Ours works on everything, as the original's does with TSX off.
- **SSAA and FXAA always work.** The original needs TSX for them.

## Ambient occlusion
Asked for: 2027-01-02, without the original's cost. Off at first, as in the original (`../tsc-spec/specs/ambient-occlusion.md`).

- **Half the size, 8 samples, then smoothed.** The original takes 16 at full size and leaves them grainy. Radius, strength and
  bias are the original's, but the radius ends at a tenth of the picture and nothing is done where it is under two pixels.
- **From the depths alone.** There is no G-buffer, so normals are those of the triangles, without normal maps.
- **The ambient part is taken away as a share.** Each solid surface leaves in the alpha how much of its colour is ambient
  light, so all three colours lose alike, and lamplight stays. It multiplies with light maps, where the original takes
  the larger of the two. Cut-out surfaces with MSAA on use one share for the whole picture.

## Thin things
Agreed: 2026-12-24, against flicker. The original draws these as they are modelled, so they break up into dashes.

- **Wires are strips that face the camera**, blended by how much of each pixel they cover, at every antialiasing level.
  They keep their thickness, texture and shade. This goes for overhead wires and their droppers, and for parts of
  scenery models with the plain diffuse shader that are at least 1 m long and at most 3 cm from the middle to the edge.
- **Order.** Wires leave no depth. They are drawn after the last blended surface that does, so glass behind that one
  does not tint them.
- **Cut-out surfaces have soft edges with MSAA on** (alpha to coverage). Without MSAA they are cut off hard, as in the
  original. Fences that the original blends stay as they were.
- **Flat fences show one side at a time.** Their two sides are strips in the same place, and the original draws both
  from both sides. We draw such a pair one-sided, so that they do not flicker through each other. Every other strip
  shows from behind too, as in the original.

## Saved games
Agreed: 2026-12-27.

- **Unread messages are saved.** The original does not save the messages on the screen, only which event each raises when it
  is closed. So a scenario that waits for a message to be closed never goes on after loading. We save the messages
  that have not been closed and show them again, and closing one raises its event as usual.

## Drawing order and lamps
Agreed: 2026-12-24, for speed. The picture is meant to stay the same; only the way to it differs.

- **One forward pass.** The original with TSX on fills a G-buffer and then adds each light's volume to it. We light
  each surface as it is drawn, which is what lets MSAA smooth the whole scene.
- **Lamps by place.** The view is cut into a grid, by height, width and depth, and each cell gets a list of the lamps
  whose range reaches it. A pixel, also of the ground, only works those out. A lamp left out would have added nothing.
- **Near to far.** Solid models are drawn from the nearest to the farthest and the ground after them, so that what is
  hidden costs little. Where the ground and a model are at exactly the same depth, the model shows.
- **Scenery is sorted behind the scenes.** While driving, new tiles are read by a sixth of the threads, or by all of them
  if one that can be seen is missing. They show a few frames after they are read, a kilometre before they are needed.
- **Parts out of view** are left out one by one, not only whole models.

## AI trains take their track as they go
2026-12-27 (E47). Spec: `ai-traffic.md` rules 1, 16 to 19.

- **No timetable ahead.** The original works out when each train is where for its whole way, and rests on that. Ours asks for the
  track to the next signal shortly before it would have to brake for want of it. Speeds, stops, departure times and
  who goes first follow the same rules, so times are the same where nobody waits, and may differ where trains do.
- **Points ahead.** They are set for the train that uses them next, however far off, as in the original. When that is comes from
  running each train ahead as if nothing held it up, renewed every 30 s, not from bookings that already allow for each other.
  So that two trains cannot wait for each other for good, the player gets points from a train held up for a minute,
  and a train held up for the player's gets them after five.
- **Single lines.** Instead of planning around each other, a train is let in only as far as a signal where no other
  train still has to come the other way over the track it would stand on.
- **A train held up** stops 10 m short of the signal.
- **Steam engines** pull at 0.25 m/s² up to 27 m/s, as long as their simulation is not read.

## D04 Each end keeps its own outside view

Agreed: 2026-12-27. Status: implemented in `camera::external`.

- **Original:** with end vehicles facing opposite ways, key 2 or 3 bringing back an end's remembered angles still adds
  the half turn, so that end is then seen from the other side and 2 and 3 seem to be swapped. See rule 7 of "External"
  in `../tsc-spec/specs/camera-input.md`.
- **Engine:** remembered angles are used as they are; only angles carried over from the other vehicle take the half turn.

## D05 Our task list hides the task's sign behind it

Agreed: 2026-12-31. Status: implemented in `viewer::window`.

- **Original:** the sign over a task's place is under the task list, which lets it show through. See rules 18 to 23 of
  `../tsc-spec/specs/task-list.md`.
- **Engine:** the sign is under the list in both looks, so that it never covers a task. Our own list is nearly opaque, so a
  sign behind it can hardly be seen until the camera turns.
- The distance on the next-stop card is ours and shows however far the stop is, by the same way as the sign's.

## D06 The task's sign has a modern look too

Asked for by the user: 2026-12-31. Status: implemented in `viewer::target_sign::modern`.

- **Original:** a disc that shrinks with the distance and an arrow at the edge, from the game's pictures (rules 18 to 23 of
  `../tsc-spec/specs/task-list.md`). It is what "HUD style: Classic" shows, as the original draws it.
- **Engine:** the modern HUD has a card with the job, the name and the distance on a stem. It is always as large, and a chevron
  shows the way to a place out of view, or under the task list.

## D07 Plants that turn to the camera throw shadows

Chosen while making foliage throw shadows, not yet agreed. Status: implemented in `render::model::cast`.

- **Original:** the shaders of flora that faces the camera have no technique for the shadow maps, so it throws none. See rule
  54 of `../tsc-spec/specs/environment.md`.
- **Engine:** it is drawn into the maps facing the light, and as far behind itself as it is wide, or half of it would be in its own
  shadow. So the shadow begins a little away from the trunk.

## Signals have settled before a drive begins

- **Original:** not looked up.
- **Engine:** the signals' scripts run for a second while the route loads, so lamps are lit from the first frame instead of
  fading in. Nearly all of a route's signals fade at once at the start, which took over 150 ms a frame. No train moves
  meanwhile.
