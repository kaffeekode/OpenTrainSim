# Subsystem index

Status: `none` · `stub` · `draft` · `verified` · `frozen` (see CLAUDE.md).
Keep "Open questions" short; details live in the spec file.

| Subsystem | Status | Spec file | Open questions |
|---|---|---|---|
| Game architecture (plugins, singletons, vtables) | stub | specs/architecture.md | Which initialiser is which plugin? |
| Script lifecycle (load, Initialise, Update tick) | draft | specs/script-lifecycle.md | Restart, simulation speed-up? What reorders the update list? Saving and going on: save-load.md. |
| Lua runtime (version, numbers, libraries, errors) | draft | specs/lua-runtime.md | Signal and scenario scripts not probed for libraries. Native results are never booleans (0/1 integers). Where are errors reported? Implemented in `tsc-engine/crates/lua` (own 5.0.2 VM). |
| Lua API surface (catalogue) | draft | specs/lua-api/README.md | 177 names; args/returns from public docs for most; the 52 without one were read in IDA (unconfirmed by captures). 13 of 18 object types and all 5 `SysCall` managers traced (S02). |
| Controls & control values | draft | specs/controls.md | Analogue input? |
| Driver's HUD and gamepad | draft (static) | specs/hud.md | Steam values; how fast the stick turns the view |
| Train physics (traction, resistance, adhesion) | draft | specs/physics.md | Electric traction, resistance and gradient traced (T07, T08, T13, T14); adhesion and diesel static only. Small force loss on the Class 166 unexplained. Slip onset? |
| Brakes (air, vacuum, dynamic) | draft (all kinds but steam from IDA; air first car checked against captures) | specs/brakes.md | No capture of followers (the application grows along the train), vacuum, dual or loco brakes; gauge writers; steam brake |
| Steam simulation | draft (static) | specs/steam.md | Heating, ejectors, compressor, troughs, simple control modes. Formulas not run in the oracle. |
| Particle emitters | complete (static) | specs/particles.md | No picture compared. |
| Road traffic | draft (static) | specs/road-traffic.md | Side of the road, where crossings stop it; no picture compared. |
| Consist, coupling & consist messages | draft (bogie and body placement, follower movement, coupling, uncoupling, collisions, reversing, vehicle numbering) | specs/consist.md | Coupling not captured; message delivery order and direction? |
| Signalling & signal scripts | draft | specs/signalling.md | One Quick Drive capture. Plate text, GetId and OnConsistPass facing read in IDA. 10/11 unseen at run time; link speed unit; approach control values. |
| Level crossings | draft | specs/level-crossings.md | When `SetState` is called; no capture with a train near. |
| Track, routing & junctions | stub | specs/track.md | Class survey and script queries for limits and curvature done. Follower overrides, node ribbon choice, how consists use followers. |
| Route setting & dispatcher | draft (static) | specs/dispatcher.md | - |
| AI trains | draft (static) | specs/ai-traffic.md | Stopping place, rescheduling, portals, coupling (G08). |
| Scenarios, timetables & instructions | draft (static) | specs/scenarios.md | Relay scenarios and achievements not read. |
| Passengers (platforms, boarding, seated) | draft (static) | specs/passengers.md | Platform sound, obstacle classes; no capture. |
| Time, weather & environment | draft | specs/environment.md | Lighting, weather changes, legacy fog and sky dome done. No capture. |
| SilverLining integration | draft | specs/silverlining.md | No picture compared; whether it updates while paused. |
| SilverLining sky and light colours | draft | specs/silverlining-sky.md | Colours checked by running the game's code. Drawing of sun, moon, stars and flare only read. |
| SilverLining clouds | draft | specs/silverlining-clouds.md | Number, sizes and drift checked the same way. Light on them only read; no picture compared. |
| Lights (lamps, headlights, glare) | draft | specs/lights.md | Lamp falloff, cones, night flag, head/tail lights, glare and lens ghosts from IDA; not compared with a capture (Q94, Q113). |
| Terrain drawing (ground textures) | draft | specs/terrain.md | Triangle diagonal? Detail and distant textures. |
| Antialiasing (FXAA, MSAA, SSAA) | draft (static) | specs/antialiasing.md | Not checked against the running game. |
| Ambient occlusion (SSAO) | draft (static) | specs/ambient-occlusion.md | Names of the levels; no picture compared. |
| Water surfaces | draft (static, one screenshot) | specs/water.md | Which look each `DetailWater` value gives; fog. |
| Rain on the windows, wipers | reviewed (static) | specs/windscreen-rain.md | No capture. |
| Animation, nodes & cab display | draft | specs/animation.md | — |
| Sound | draft | specs/sound.md, specs/sound-train.md | crates/sound |
| Camera & input | draft (every player camera read statically) | specs/camera-input.md | Base FOV; untethered and derailment cameras; nothing checked against a capture. |
| Cab mouse input (click, drag, hover) | draft (static) | specs/cab-input.md | Does a drag skip `OnControlValueChange`? Ray origin matrix not traced to the camera. |
| Route map (full-screen 2D map) | draft (static) | specs/route-map.md | Hide conditions of mileposts and signals; nothing checked against a capture. |
| Task list and action buttons (F1) | draft (static) | specs/task-list.md | Scaling, long briefings, a time offset; nothing checked against a capture. |
| Front-end menus (Scaleform) | draft (screen flow and call API; static) | specs/menus.md | Return shapes of scenario and quick drive queries; in-drive menus. |
| Save / load, rolling starts | draft (static) | specs/save-load.md | — |
| SERZ container (`.bin` and most data) | draft | specs/serz.md | Game's reaction to bad files? |
| File formats (every extension) | draft | specs/formats/README.md | Structures solid, field meanings thin; loose vs `.ap` priority? `.dlg` controls decoded except the rarer kinds. |
| Trace tooling (tq, hook log format) | draft | traces/README.md | Hook built (T12, tools/hook/), first live capture read cleanly by tq (2026-12-18). `Register` records and `tools/probe/` added 2026-12-19. |
