# Environment: time of day, lights, reflection

Status: draft (lighting and weather read in IDA 2026-12-21, sky dome 2026-12-27; not checked against a capture)
Related Lua API: [GetTimeOfDay](lua-api/GetTimeOfDay.md); `SysCall` `WeatherController:SetCurrentWeatherEventChain`,
`GetCurrentPrecipitationType`, `GetPrecipitationDensity`, `GetPrecipitationSpeed`
Evidence: IDA; `Core_Summer.bin`, weather blueprints and `dev/Shaders` in the install.

## Purpose
The route's sky blueprint and the weather give the sun and moon, the colours of the lights and sky,
and so the look of everything at a given time of day.

## Inputs
| Input | Units | Range | Source |
|---|---|---|---|
| Time of day `t` | s | 0–86400 | scenario start time, then the clock (× `TimeScaler`) |
| Sky blueprint `cSkyInfoBP` | – | one per season | route's `Skies`; the game's are `Kuju/RailSimulatorCore/TimeOfDay/Core_<Season>.bin` |
| Cloud darkening `c` | – | 0–1 | weather pattern, rule 14; always 0.5 with a SilverLining weather |
| Weather | – | – | scenario's `WeatherBlueprint` and optional `WeatherExtensionBlueprint`; without a scenario, the route's `WeatherBlueprint` (rule 9) |
| Ambient level, contrast level | – | default 10 | player profile (`AmbientLevel`, `ContrastLevel`) |

## Sun and moon
`SkyTimeInfo` has `InfoSun` and `InfoMoon`, each with `RiseTime`, `SetTime` and `AzimuthAngle` α
(radians). Summer: sun 05:00–21:00, α = −1.0; moon 20:00–05:45, α = 0.5.

1. Angle θ, with all time differences taken modulo 24 h: from rise to set
   θ = π·(t − rise)/(set − rise); from set to rise θ = π + π·(t − set)/(rise − set).
2. Unit vector towards the body (X east, Y up, Z north):
   P = (cos θ, sin θ · cos α, sin θ · sin α).
   It rises due east, sets due west, and with α < 0 passes to the south. It is highest halfway between
   rise and set, at an elevation of 90° − |α|.
3. The sun light travels along −P. While the body is below the horizon its light is flattened: it
   comes horizontally from due east or due west, whichever side of the sky the body is on.

## Colours at time t
The blueprint has eight `cTODColour` entries (`BreakOfDawnTOD` … `MidnightTOD`), each with a `Time`.

4. Take the latest entry whose time is not after `t` (cyclically) and the one after it. Every colour
   and number is interpolated linearly between them by the time.
5. Saturation and darkening factor `s = 0.6 + 0.4·(1 − c)`. Luminance `L = 0.30 R + 0.59 G + 0.11 B`.
   `F` is the lightning flash colour (zero otherwise). `k_c = ContrastLevel/20 + 0.5` and
   `k_a = AmbientLevel/10`, both 1 by default. Colours are stored values, no sRGB conversion.

| Result | Formula |
|---|---|
| Sun light | clamp01(`SunLightColour` · s · k_c) |
| Ambient | clamp01((`AmbientColour` · s + F) · k_a) |
| Moon light | `MoonLightColour` · s |
| Back fill lights | `BackFillColour` · s |
| Up light | `UplightColour` · s |
| Upper, lower sky and sun glare colour | s·(L + s·(C − L)) + F |
| Cloud colour | `CloudColour`, alpha × (1 − mean of F) |

`SkyGradientHeight` and `SunGlareAmount` go to the sky dome as they are. `FogColour` (with
`FogStart`, `FogEnd`) goes to the weather controller.

## Which lights reach a surface
6. There are five directional lights:

| Light | Travels along | Colour |
|---|---|---|
| Sun | rule 3 | sun light |
| Sun back fill | the sun light's direction with X and Z negated | back fill |
| Moon | rule 3, for the moon | moon light |
| Moon back fill | the moon light's direction with X and Z negated | back fill |
| Up light | (−P.x, P.y, −P.z), P = the sun's, or the moon's while the sun is down: from below, on the body's side | up light |

7. With the graphics option "Deferred Mode" on, only **one** is used: the sun while it is above the
   horizon, else the moon. A lit surface is colour · (ambient + light · max(0, N·L))
   ([formats/shaders.md](formats/shaders.md)).
8. With it off, all five are listed in this order, and the surface shaders take the first three: by
   day the sun, its back fill and the up light; by night the moon, its back fill and the up light. A
   shader's n-th `DIRECTION` and `LIGHTCOLOR` slot takes the n-th light of the list, and the colour
   arrives as stored, unscaled. Object, loft and track shaders have three slots; the distant terrain
   shaders have one (the near ground's was not traced). At a summer noon the back fill is about 0.93
   against the sun's 0.98, so this path is much brighter than rule 7: an upward surface gets about
   1.4 times its colour (arithmetic, not checked against the game).

## Which weather runs
9. The scenario's `WeatherBlueprint` is either a `cWeatherPatternBP` (the `RW_*` files, "legacy"
   below) or a `cSilverLiningWeatherBlueprint` (`SL_*` and many add-on "3D" files).
    Which file: when the time-of-day module starts with no scenario, `Weather/Default.xml` (and the sky
    `TimeOfDay/Default.xml`) of the core set. Loading a route then applies the `WeatherBlueprint` of its
    `RouteProperties.xml`, with no extension; an empty ID leaves the weather as it was. A scenario's
    `WeatherBlueprint` and extension replace it (that the scenario is applied after the route is
    inferred). Rules 10 onwards apply to whichever it is.
10. SilverLining is off when the graphics hardware check fails or graphics option 56 is off. A
    SilverLining weather is then replaced by a shipped legacy one, chosen by its `WeatherArchetype` and
    by the hour at load (night: before 06:00 or from 17:00). All in `Kuju/RailSimulatorCore/Weather`:

| Archetype | Day | Night |
|---|---|---|
| Clear | `RW_Clear` | `RW_Clear` |
| Overcast | `RW_Overcast` | `RW_Night_Overcast` |
| Rain | `RW_Overcast_HeavyRain` | `RW_Overcast_HeavyRain` |
| Storm | `RW_Stormy_HeavyRain` | `RW_Stormy_HeavyRain` |
| Cloudy | `RW_Cloudy` | `RW_Night_Cloudy` |
| Foggy | `RW_Foggy` | `RW_Night_Foggy` |
| CloudySnow | `RW_Foggy_Snow` | `RW_Overcast_Snow` |

`-DisableSilverLining` on the command line stops the library being created.

## Legacy weather pattern
Fields of `cWeatherPatternBP`:

| Field | Content |
|---|---|
| `WeatherTypeClear`, `…Overcast`, `…Rain`, `…Storm` | types 0–3: `WindDirection` (rad), `WindSpeed`, `PrecipitationType` (rain 0, sleet 1, hail 2, snow 3), `PrecipitationDensity` (0–1), `PrecipitationSpeed`, `FogOverride`, `FogColour`, `FogStart`, `FogEnd`, `BlendInTime` (**minutes**), `CloudType` |
| `PrecipitationRain`, `…Sleet`, `…Hail`, `…Snow` | particle look (offsets, UVs, alpha, streak, texture) |
| `CloudClear`, `…Overcast`, `…Rain`, `…Storm` | `WispyLayerAlpha`, `ThickCloudLayerAlpha`, `StormLayerAlpha`, `ColourDarkeningIntensity` |
| `WeatherEvent` | list of `Type` (clear, overcast, rain, storm) and `Time` (**minutes** it lasts) |
| `AudioControl` | sound proxy for wind, rain and so on |

`LightningDensity` and `LightningFrequency` appear in the files but the class has no such fields.

11. At load, `t0` = time of day, and the first event's type applies at once (no blend).
12. `e` = minutes of time of day since `t0` (add 1440 if negative). The current event is the last one
    whose start (the sum of the earlier `Time`s) is ≤ `e`. The list does not repeat: after the last
    event's start it stays. So weather changes by itself during a scenario whenever the list has
    different types in it.
13. When the event changes, the "from" state is the previous event's full target (even if its blend had
    not finished) and the target is the new type. Weight `w = clamp01((e − start) / BlendInTime)` of the
    new type (0 minutes: 1).
14. Blend of from and target by `w`: wind direction along the shorter arc; wind speed, precipitation
    density and speed, the precipitation look, the four cloud numbers and fog linearly; precipitation
    type and textures switch at `w` = 0.5. `c` is the blended `ColourDarkeningIntensity`.
15. Fog of one side: its `FogColour`, `FogStart`, `FogEnd` if its `FogOverride` is true, else the sky
    blueprint's fog at the current time of day (rule 4). The two sides are then blended linearly. The
    colour's alpha is not used here. A lightning colour is added to the fog colour (no legacy field
    drives it; taken as zero, inferred).

## Drawing the fog
This is the legacy (`RW_…`) weather's path. SilverLining weather sets its own, far thinner fog: silverlining.md "TSC integration".

The weather controller hands start, end and colour to `cGraphicsEngine::SetFog`, which stores the
density 1 / (end − start). The shaders that fog do it by `1 − exp(−density · distance)`
(`PostTrainVolumetricFog.fx`, `TrainGlass.fx`), towards the fog colour; neither uses the start.
`SetFog` (0x1809080A0) stores start (+0x110), end (+0x114), density `1.0 / (end - start)` (+0x118) and the colour
(+0x11C); it pushes the density to the global shader-constant block as float slot 0 (and the colour as vector slot 0),
and the shader parameter binder (0x180778675) names slot 0 `FOGDENSITY`, so the shaders get exactly that density: the
stored density is their `FOGDENSITY` (confirmed by the binding, not seen in a frame). Start and end are **also**
written as the fixed-function render states (`cGraphicsEngine::vf14`, 0x1809065D0: D3DRS_FOGENABLE, FOGCOLOR,
FOGTABLEMODE = linear, FOGSTART, FOGEND), so geometry drawn without a fogging shader gets linear fog
`(end - d) / (end - start)` and does use the start. With exponential fog and 1000 to 2000 m, 63% of the fog colour is
reached at 1000 m and 86% at 2000 m: that is as the original does it (still not compared with a screenshot).
`SetFog` also fogs the sky, only when
the end is under 1000 m: with v = clamp01((1000 − end)/1000), the amount is 2v³ + 3v² (limit taken
as 1). How the sky takes it: "The sky dome", rule 37.

**Haze colour in deferred mode.** With Deferred Mode on, `SetFog` does not use the weather's fog colour as it
stands, for geometry or for the sky:

`colour = A + (weather colour − A) · amount`

`amount` is the sky amount above. `A` is, component by component, the sky blueprint's `FogColour` at time `t`
(rule 4) times the dome's upper sky colour (rule 5). So in fog ending beyond 1000 m the distance haze takes the
sky's colour, and only fog ending at 500 m or less shows the weather's colour unchanged. With SilverLining
active, `A` comes from the library instead.

## Weather event chains (`cWeatherPatternExtensionBlueprint`)
The extension adds named chains that scripts start over the top of the legacy pattern. It has `Weather`
entries (the type fields above, named), `CloudDescription` and `PrecipitationDescription` entries they
use, and `TriggeredWeatherEventChain`s: name, `BlendOutTime` (min), `LoopMode` (`eRestart` 0,
`eHoldEnd` 1, `eStop` 2), `TimedWeatherEvent`s (`WeatherType`, `Duration` min) and `LocationEvent`s
(local effects: audio, initial and target longitude/latitude, `FollowTerrain`, `HeightOffset`,
additive lighting and colour, `Delay`, `Duration`, `FadeInTime`, `FadeOutTime`).

Field names (from the class's serialisation table, no file seen): each `Weather` has `Name`, the
type fields above but `PrecipitationType` and `CloudType`, and `PrecipitationDescription` and
`CloudDescription` (names); each timed event has `WeatherType` (a `Weather`'s name) and `Duration`.
`GlassWeatherEffectBoost` of a `Weather` adds drops on the windows; it is blended and weighted as its other numbers
([windscreen-rain](windscreen-rain.md)).

16. Nothing runs until `SetCurrentWeatherEventChain(name)`. An unknown name starts nothing (and stops
    the running chain).
17. `T` = sum of the timed durations. `L` = the larger of `T + BlendOutTime` and each location event's
    `Delay + Duration`. `e` = minutes since the chain started.
18. The current timed event is the last whose start is ≤ `e`. On a change its `Weather` blends from the
    previous event's over the new one's `BlendInTime` (as rules 13–14). The first event applies at once.
19. The chain has an overlay weight `v = fade_in · (1 − clamp01((e − T) / BlendOutTime))`:
    - `fade_in = clamp01(e / first event's BlendInTime)` until the chain has restarted once, then 1.
    - The fade-out term applies only to `eStop`; for `eRestart` and `eHoldEnd` it is 1.
20. Past `L`: `eRestart` moves the start forward by `L`; `eHoldEnd` stays; `eStop` removes the chain once
    the fade-out is done.
21. Result = pattern weather (rule 14) blended towards the chain weather by `v`, including the fog of
    rule 15. The precipitation type number stays the pattern's; density, speed and look are blended.
22. Asking for another chain while one runs sets the running one to `eStop` with `T` = now (keeping an
    earlier `T` if it was already stopping). The new one starts on the update after the old one is gone.
23. With a SilverLining weather the chain is remembered but never runs.

## Weather sound controllers
`cWeatherController::Update` (0x1809ad6e0) feeds the sound system (sound.md, "Global controllers"). Read in IDA (Q34, Q70).
- **Weather proxy** (the pattern's `AudioControl`), and the same names as global controllers, every frame:
  `WindSpeed` = the blended wind speed (SilverLining: its wind speed); `RainDensity`, `SleetDensity`,
  `HailDensity`, `SnowDensity` = the precipitation density, in the channel of the precipitation type
  (rain 0, sleet 1, hail 2, snow 3), the others 0. Legacy density: `(1 - w)·d1·(1 - c)` for the pattern
  weather plus `w·d2·(1 - c)` for the event overlay, each into its type's channel (`w`, `c` as in rules 14 and 21).
- **`Weather_Type`** (global, used only by ambient sound filters) is the **index of the current weather event's type**
  in the legacy pattern: 0 clear, 1 overcast, 2 rain, 3 storm. It is written only when the event index changes
  (and 0 at start), by the legacy branch of `Update`. It does not depend on the archetype. With SilverLining
  active the branch never runs, so `Weather_Type` stays 0 (clear) for the whole session. With SilverLining off, the
  substitute pattern (rule 10) drives it through its `WeatherEvent` list, which for the shipped files starts like this
  (first event first, then the pattern repeats the listed sequence once; see rule 12):
  `RW_Clear` clear; `RW_Cloudy`, `RW_Night_Cloudy` clear, overcast, ...; `RW_Overcast`, `RW_Night_Overcast`
  overcast, clear, ...; `RW_Overcast_HeavyRain` overcast, clear, rain, ...; `RW_Stormy_HeavyRain` rain,
  overcast, clear, ...; `RW_Foggy`, `RW_Foggy_Snow`, `RW_Night_Foggy` rain, overcast, clear, ...
  So the sound weather changes over time and a Rain or Storm archetype does not hold "rain" or "storm".
  (`Weather/Default.xml`: clear, overcast, clear, overcast, clear, 20 minutes each.)

## SilverLining weather
Fields: `WeatherType` list (`TypeName`, `WindDirection` in degrees, `WindSpeed`, wind altitude range,
`CloudLayer`s, `CrepuscularEffect`), `WeatherTransition` list (`TypeName`, `Time`, `TransitionTime`),
`WeatherArchetype`, `TerrainShadows`, `FogOverrideEnabled`, `FogColour`, `FogEnd`, time zone override
(`GMTOffset`, `DSTOffset`), audio override, `NearClipAdjustment`.

24. The first `WeatherType` applies at load. After `Time` **minutes** (strictly more; the latest one
    passed wins) the named type takes over, blending over `TransitionTime` minutes: wind and crepuscular
    effect linearly, the old cloud layers faded out and the new ones in. Every `SL_*` file in the core
    set and the ECML South set has an empty transition list, so they do not change.
25. Precipitation (details and the ramp in [silverlining](silverlining.md)): for each cloud layer with a `PrecipitationType`, strength = min(1,
    `PrecipitationRate`/30); the largest gives the density and type (rain → 0, dry or wet snow → 3,
    sleet → 1). `GetPrecipitationSpeed` is 1.
26. The library is given the route origin's latitude and longitude, the scenario date, the time of day
    and a time zone: the blueprint's override (`GMTOffset`, plus `DSTOffset` on daylight-saving dates),
    else the route's, else longitude·24/360 hours. Its clock is reset when more than 120 s from the game's.

### SilverLining colours and lights
The game asks the library (`data/SilverLining/` resources) and then treats the results as below. `s` =
0.6 + 0.4·(1 − 0.5) = **0.8**, because `c` is fixed at 0.5.

| Result | With SilverLining |
|---|---|
| Sun light | clamp01(library sun colour · s · k_c) |
| Moon light | library moon colour · s (greyscale if the library's moon-grey flag is set) |
| Ambient | clamp01((library ambient colour · s + F) · k_a) |
| Sun and moon directions | away from the library's sun and moon positions (replace rules 1–3 for the lights) |
| Back fill, up light, sky, sun glare, cloud colours | still from the sky blueprint (rules 4–5) |

The sun, moon and ambient colours themselves come from the library's physical atmosphere model
(spectral transmission for latitude, date, time, then tone mapping): [silverlining-sky](silverlining-sky.md).
Only the weather controller reaches the library (through `cSilverLiningWeather`); legacy weather,
the sky blueprint and the lights do not depend on it. The flattening of a body below the horizon (rule 3) applies to the library's directions too.

Time and place: the route's origin and the scenario's date and clock. Universal time = clock − zone. The zone is the weather's own if it overrides it, else the
route's `TimeZone` when `HasTimeZoneSet`, else longitude / 15 h. `SummerTime` is added when the scenario's `Season` is 1. The route's two values are in seconds.

## Reflection cube map
The game loads `dev/cubemap.dds` (128×128 DXT1, all six faces, mipmaps) once, as the texture
`cubemap`. It is a fixed picture: it does not follow the time of day or weather, and the reflection is
is scaled by the global light colour: the colour of the reflection is multiplied by it
(`DeferredDirectional.fx` `PS_Directional`, `TrainGlass.fx`). That colour is `cLightManager` +772 (`vf34`, set by
`vf35` at `0x18095c460`): the ambient colour plus the sum of the lights in use (one in deferred mode) divided by
(1.33 × their count), each channel capped at 1, so the reflection is dim at night. That it fills the models' `dummy` slot is inferred (the binding was not
traced).

27. `cRouteBlueprint` has `SpringCubeTextureID`, `SummerCubeTextureID`, `AutumnCubeTextureID` and
    `WinterCubeTextureID`. In `GameManagerVC64.dll` nothing reads them: only the class's own
    construction, destruction and file loading touch them. A set one therefore does nothing; ignore them.
    (Checked by searching the code for reads of the four fields; no unpacked installed route sets one.)

## The sky dome
Drawn by `cSkyDomeSingleton` only while SilverLining is not active; otherwise the library draws the sky
(silverlining.md) and nothing here applies. With SilverLining off, a SilverLining weather has been replaced by
a legacy one (rule 10), so the dome, its darkening `c` and its cloud alphas are that pattern's.

### Data
Sky blueprint fields:

| Field | Content (core set) |
|---|---|
| `skyDomeMesh` | model, `Kuju\RailSimulatorCore\Environment\Sky\[00]sky` |
| `skyDomeTex` | 32×32 texture, not used by the shader |
| `SunTexture`, `MoonTexture` | DXT3, 256 and 512 pixels square; the moon is a single picture |
| `SunRadius`, `MoonRadius` | 35, 35 |
| `SunScaleVal`, `MoonScaleVal` | 5, 1 |
| `NumberOfMoonPhases` | absent: 1 |

Each `cTODColour` also has `SkyGradientHeight` (summer: 35, 40, 80, 80, 60, 40, 20, 30), `SunGlareColour`,
`SunGlareAmount` (100, 500, 1000, 1000, 1000, 500, 0, 0) and `CloudColour`.

The model's nodes: `skyhack` (root, translated (0.0099, 6.044, 0); the dome, shader `TrainSkyDome.fx`, about
95.7 in radius, y −24.29 to 57.43) and three children translated (−0.0099, −86.044, 0): `cloud_storm` (about
100 in radius), `cloud_wispy` (94) and `cloud_thick` (97), the last two also turned 90° about Z. The cloud
spheres use `Lit3DirSingle`, blended, two-sided, without depth writes; their normals point inwards and their
UVs tile. Material diffuse 1, ambient 1, emissive 0. No installed model has the `stars` or `cloudband_1`..`3`
nodes the code looks for.

### Rules
28. The dome is centred on the camera and scaled (16, 8, 16). A node's matrix is, applied to a vertex in this
    order: the node's turn (rules 33, 34), its local matrix, the root's local matrix, the scale, the move to
    the camera.
29. Order: dome, sun, moon, storm layer, thick layer, wispy layer. All at the farthest depth
    (viewport MinZ = MaxZ = 1), with no depth writes. A layer whose alpha is 0 is not drawn.
30. Dome colour. Per vertex: `lerp(lower, upper, clamp01((y + 20) / SkyGradientHeight))`, `y` in the mesh's own
    units. Per pixel, added: `pow(clamp01(dot(sun, view)), SunGlareAmount) · glare`, `view` the unit vector from
    the camera to the pixel, `sun` towards the **sun** at all hours. Direct3D's `pow(0, 0)` is 1, so an amount
    of 0 adds the whole glare colour everywhere. Upper, lower and glare are those of rule 5;
    `SkyGradientHeight` and `SunGlareAmount` are interpolated as rule 4.
31. Sun and moon: a square facing the camera at `camera + radius · P` (rule 2), half size the `ScaleVal`, so the
    sun's picture (its glow included) spans 16° and the moon's 3.3°. Texture coordinates run left to right and
    top to bottom, half a texel inset. White, straight alpha blend with the texture's alpha. Drawn also below
    the horizon; terrain hides them. The moon's phase cell is only set by `SetBodyPhase`, which nothing was
    found to call: cell 0.
32. Cloud layers are fixed-function. Per vertex: `lit = clamp01(ambient + light · max(0, N·L))` with the
    deferred mode's one light (rule 7); N normalised. Pixel: `rgb = lit · texture · CloudColour`,
    `a = texture alpha · layer alpha`, blended by source alpha. The layer alphas are the pattern's
    `WispyLayerAlpha`, `ThickCloudLayerAlpha`, `StormLayerAlpha`, blended as rule 14. The alpha of
    `CloudColour` is replaced. The `Clouds.fx` scattering path is bound only for materials whose name starts
    with "clouds", which none of these do. In deferred mode no fixed-function fog applies to them.
33. Wispy and thick layers share one accumulated turn. Each frame, with `d` = frame time × wind speed and `φ`
    the wind direction (radians): first a turn about Z by −sin φ · d · 0.003, then about X by −cos φ · d · 0.003
    (Direct3D row matrices `Rz · Rx`), appended after the turn so far.
34. Storm layer: a turn about X by the sum of d · 0.003, wrapped at 2π.

### Fog on the sky
35. Sky pixels (dome, sun, moon and clouds together) are fogged by the same post pass as the scene
    (`PostTrainVolumetricFog.fx`).
36. They have no depth of their own, so the pass takes the view depth `z = amount · (50000 − 0.05) + 0.05`
    (`VIEWPLANES` keeps the shader's default; the DLL never sets it).
37. Distance = `z / cos(angle from the camera's forward)`, fog = `1 − exp(−density · distance)`, towards the haze
    colour of "Drawing the fog". `amount` 0 leaves the sky clear. With SilverLining active the amount is 0.
    The shader's sun glare term uses light 1, which deferred mode does not have: it adds nothing.

## Rain and snow
Of a legacy weather; a SilverLining one has the library's own (`silverlining.md`). CONFIRMED in code (`cWeatherController` +440: set-up
`0x180a281c0`, update `0x180a28510`, draw `0x180a29420`, shader `dev/Shaders/Rain.fx`), not compared with the running game.
38. 6000 drops at most, of which density × 6000 are shown, whatever their size. They are in a box of 40 m a side whose middle is 22 m
    ahead of the camera, along its line of sight, and one that leaves it comes in at the opposite side.
39. They go (sin φ · wind, −`PrecipitationSpeed`, cos φ · wind) metres a second, with φ the wind's direction, and each by up to
    0.03 m/s sideways and 0.02 down on its own. (The clouds' x goes the same way, but not their z: rule 33.) The step is the frame's
    real time, at most 1/15 s.
40. A drop is a flat picture. Its lower corners are at its place, its upper ones at its place − s, with s = (velocity / 60 − how far the
    camera has moved since the last frame) × `ParticleStreakMultiplier`, at most 4 m long: at speed rain slants towards the train. Then
    `BottomLeftViewSpaceOffset` and `TopRightViewSpaceOffset` are added to the right and up as the camera sees it.
41. Alpha: `AlphaTop` and `AlphaBottom` / 255, × clamp((1600 − d²) / 320), d the distance from the camera: whole up to 35.8 m. None is
    shown within 6 m, which keeps cabs dry, nor inside a volume that blocks precipitation (rule 43).
42. Colour: the picture × the global light colour (ambient + the lights in use / (1.33 × their number), at most 1). No fog, no depth
    writes, both sides. Without a `TextureID` nothing is drawn. All numbers of the description blend as rule 14; the picture
    changes half way, but an empty one never replaces another (`BlendWeatherType` `0x1809af9d0`).
43. `cOcclusionVolumeBlueprint` with `BlocksPrecipitation` (the core set's "Tunnel Occlusion Volume") is a box round its object's origin.
    Its size is the `Width`, `Height` and `Length` the route saved in the object's `cVolume`, else the blueprint's. Tested:
    `cOcclusionVolumeComponent::vf0_o48` `0x1809c1d00`, for those within 40 m of the camera.

## Dark tunnels
Two things keep daylight out, and neither touches the lamps. Both are per pixel. Deferred Mode only, except rule 48.

44. A `cOcclusionVolumeBlueprint` with `LightOcclusionEnabled` darkens the box of rule 43. After the sun, ambient, highlight and
    reflection are in the picture, and before point and spot lights are added, each box in view replaces them:
    `lit = mix(lit, albedo · ambient · Colour.rgb, Colour.a · f)`. No limit on their number. The core set's has black with alpha 0.847.
45. With `p` the place in the box (−0.5 to 0.5 on each axis), `n` the normal put through the same matrix and normalised, and
    `d = normalize(p + (0, 1, 0)) · n`: on each axis `t = clamp01((1 − 2|p|) · (1 − d/2) / Fade)`, `f` = the product of the three `2t − t²`.
    `Fade` is `FadeWidthPercent`, `FadeHeightPercent`, `FadeLengthPercent` (parts of 1, not percent).
46. The route's `cOcclusionVolumeComponent` replaces `Colour` and the fades if its `Saved` is true. The component starts with
    fades 0.25 and colour (0.1, 0.1, 0.1, 1). Alpha 0 is used for boxes that only keep rain out.
47. Only surfaces whose shader writes `NORMALMAT_LIT` are changed: not unlit ones, the sky, or rule 48's. What is drawn after the
    lighting pass is not changed either, but for `TrainGlass`, `TrainGlassWeatherEffects` and `LoftPostDPPTexDiffSpec` (wires),
    which do the same sum for four boxes unless `IgnoreForwardShaded` is set.
48. The lofts `LoftTunnelTexDiff`, `LoftTunnelTexDiffTrans` and `LoftTunnelBumpSpec` multiply sun and ambient by a value of each corner:
    1 at the first and last ring of the sweep, 0 at all others. If the first (last) step is 9 m or longer, a ring is added 9 m
    from that end. So daylight fades out over at most 9 m, at both ends of every piece. This also works without Deferred Mode.

## Shadows of the sun
Deferred Mode only, and only with option 22 `DetailHighDetailShadows` on. What the shaders do is from the installed ones
(`ShadowFns.fxh`, `DepthFns.fxh`, `DeferredDirectional.fx` and those of the materials).

49. The sun (or moon) has one shadow map for each part of the distance from the camera. The result, 0 to 1, multiplies the
    light's diffuse part and its highlight, not the ambient light, and so does the cloud shadow of its place. A surface that
    faces away from the light is in shadow. For flora without a normal it scales the global light above the ambient.
50. Parts end at these distances (the table's share times 2500 m). Cab and passenger view (taken to be cameras 0 and 5)
    have their own. The nearest is only as long as a cab, presumably so that roof and walls keep the sun off the desk:

| Level | Parts end at, outside views | In cab and passenger view | Map, pixels a side |
|---|---|---|---|
| 0 | 250 m | 100 m | 512 |
| 1 | 125, 250 m | 2.5, 100 m | 640 |
| 2 | 25, 100, 750 m | 2.5, 100, 750 m | 768 |
| 3 | 20, 40, 125, 750 m | 2, 5, 100, 750 m | 1024 |
| 4 | 12.5, 25, 62.5, 187.5, 750 m | 1, 2.5, 25, 187.5, 750 m | 1024 |

    Level = 5 − option 30 `DetailShadowQuality`, at most 4 (that the option's own number goes in is inferred).
51. A pixel takes the mean of 3 × 3 comparisons at high and medium quality, one at low, each smoothed over 2 × 2 texels.
52. A place is looked up in the nearest part whose map contains it, whatever its distance. Beyond the last map it is lit.
    The shader can blend into the next part near the edge of a map, and from the last one to lit; whether that is switched
    on was not found.
53. Before the comparison a place is moved towards the light by a constant and by a second one divided by normal · light, both
    growing with the size of a texel, and by 0.005 of its depth in the view.
54. What throws a shadow is what has a shader with a depth technique: nearly all of the `Train…`, `Loft…`, `Tex…`, track,
    `Skin…`, `TrainFlora` and water ones.
    - Cut out by the alpha test of the material. Where the alpha is over 0.5 instead: `TrainGlass`, the blended lofts, decal lofts.
      Never cut out: `TrainSpecEnvMask`, the palette shaders, vertex coloured ones.
    - `TrainShadowOnly` and `TrainShadowOnlyDiffuse` are drawn into the maps only.
    - None of their own: `TrainViewFacingFlora`, `TrainUprightViewFacingFlora`, `TrainGlassWeatherEffects`, `StencilShadow`,
      particles and the older named materials.
    - The terrain is drawn into them lowered by 2 m along its normals. Lofts show both sides, the rest what the material shows.
55. Not traced: whether `CastsShadows` of a render blueprint decides it too (installed ones have `eFalse` for the glow of lamps and
    little else), and which models of the vehicle the camera is in are drawn into the maps.

## Timing
Lights and sky colours are recomputed by the time-of-day update; the clock advances by frame time ×
`TimeScaler` and wraps at 86400. Weather is updated each frame and measured in that clock's time.

## IDA references
| Rule | Function | Address | What is there |
|---|---|---|---|
| Clock | `cTimeOfDay::Update` | `0x18060c270` | time + dt × scaler (+0x14), wraps |
| 1, 4–6 | `cTimeOfDay::UpdateLighting` | `0x18060d6f0` | angles, blend, factors, light directions and colours |
| Inputs | `cTimeOfDay::LoadSkyBlueprint` | `0x18060ca60` | entries of 192 bytes from +0x58; rise/set/azimuth +0x20 (sun), +0x38 (moon) |
| 2 | `cSkyBody::SetAngle` | `0x180d129e0` | rotation by azimuth then angle |
| 3 | `cSkyDomeSingleton::GetBodyDirection` | `0x180d0f6d0` | 0 sun, 1 moon |
| 7, 8 | `cLightManager::RebuildDirectionalLights` | `0x18095bf80` | which lights, in which order; light slots +0x80, 120 bytes each |
| 8 | `cLightManager::vf29` (list entry n); shader parameters set by `0x180776650` | `0x18095c3f0` | entry n to slot n; colour from light +0x10, direction +0x4C |
| 7 | `cGraphicsEngine::vf7` | `0x180903e80` | Deferred Mode (+0x259) from graphics option 46 and hardware support |
| 7 | `cGraphicsEngine::IsDeferredMode` | `0x1808d1050` | flag at +0x259 |
| 9 | `cRouteManager::vf20` (called by `cRouteManager::vf6_o8` on game event 4) | `0x180c5c720`, `0x180c5e7d0` | route properties' weather ID (+0x158) to the weather controller |
| 9 | `cScenarioProperties::vf50`, `cTimeOfDay::vf4_o8` | `0x180cefab0`, `0x18060d3b0` | scenario's weather; the defaults |
| 9, 10 | `cWeatherController::SetWeatherBlueprint` | `0x1809ab5a0` | SilverLining substitute, legacy load |
| 10 | `cWeatherController::GetWeatherIDForType` | `0x1809af2b0` | the file table |
| 10 | `cGraphicsEngine::IsSilverLiningEnabled` | `0x180909200` | hardware check and option 56 |
| 11–13, 18–20 | `cWeatherController::Update` | `0x1809ad6e0` | event index, blend weights, chain start/loop/stop (chain: blend-out +8, loop mode +0xC, timed +0x18, location +0x30) |
| 14, 15 | `cWeatherController::BlendWeatherType` | `0x1809af9d0` | type record: 56 bytes from blueprint +0xB8 |
| 14 | `cWeatherController::GetColourDarkening` | `0x1809ab550` | `c` (SilverLining: `cSilverLiningWeather::GetColourDarkening` `0x180a2b970`) |
| Fog | `cGraphicsEngine::SetFog` | `0x1809080a0` | start +0x110, end +0x114, density +0x118, sky amount +0x12C |
| 16, 22 | `cWeatherController::SetWeatherEventChain` | `0x1809ac8e0` | |
| 17 | `cWeatherController::SetExtensionBlueprint` | `0x1809ac130` | `T`, `L` |
| 21 | `cWeatherController::BlendEventWeather`, `::ApplyEventOverlay` | `0x1809afff0`, `0x1809b0a90` | |
| 23 | `cWeatherController::Update` | `0x1809ad6e0` | SilverLining takes the early branch |
| sound | `cWeatherController::Update` | `0x1809ad6e0` | global controls: `Weather_Type` at the event change (`0x1809addc2`), the five weather values every frame (`0x1809ad949`..) |
| 24 | `cSilverLiningWeather::UpdateTransitions`, `::SetWeatherType` | `0x180a2d250`, `0x180a2cd80` | |
| 25 | `cSilverLiningWeather::SetWeatherType` | `0x180a2cd80` | type table at `0x181658260` |
| 26 | `cSilverLiningWeather::SetUpTimeAndPlace`, `::Update` | `0x180a2c8e0`, `0x180a2ae00` | |
| SL colours | `cTimeOfDay::UpdateLighting`; `cSilverLiningWeather::GetSunColour`, `GetMoonColour`, `GetAmbientColour` | `0x18060d6f0`; `0x180a2c700`, `0x180a2c830`, `0x180a2c5a0` | |
| SL colours | `SilverLining::Atmosphere::GetSunColor`, `GetMoonColor`, `GetAmbientColor` | `0x18106e9e0`, `0x18106d750`, `0x18106c8a0` | library |
| 27 | `cRouteBlueprint` | | fields +0x190, +0x198, +0x1A0, +0x1A8 |
| Haze colour | `cGraphicsEngine::SetFog`; `cWeatherController::GetDistantFogColour`, `GetSkyTint`; `cSkyDomeSingleton::GetUpperSkyColour` | `0x1809080a0`; `0x1809ad5a0`, `0x1809ad540`; `0x180d0f6b0` | |
| 28 | `cSkyDomeSingleton::Render`, `::ComputeNodeMatrices` | `0x180d10040`, `0x180d12110` | |
| 29 | `cSkyDomeSingleton::DrawDome`, `::DrawClouds` | `0x180d10b60`, `0x180d10dc0` | |
| 30 | `cSkyDomeSingleton::SetColours`, `::SetGradientHeight`; `TrainSkyDome.fx` | `0x180d126d0`, `0x180d12720` | |
| 31 | `cSkyBody::Init`, `::Draw`, `::SetRenderStates`, `::FillQuad`; `cSkyDomeSingleton::AddBody`, `::SetBodyPhase` | `0x180d12c10`, `0x180d131e0`, `0x180d134e0`, `0x180d12fa0`, `0x180d0f540`, `0x180d0f630` | |
| 32 | `cHcShaderTechniqueDx::ApplyPass` (tables `0x181633E3C`), `cHcMaterialAlphaModifier::vf0`, `cGraphicsEngine::vf31` | `0x18078d2b0`, `0x181137cb0`, `0x1809077c0` | texture factor = (cloud colour, layer alpha) |
| 32 | `cSkyDomeSingleton::FindSpecialMaterials`, `::SetCloudScattering` | `0x180d11de0`, `0x180d11a30` | unused with the installed models |
| 33, 34 | `cSkyDomeSingleton::Update`; `cWeatherController::GetWindDirection`, `GetWindSpeed` | `0x180d0f780`, `0x1809ab260`, `0x1809ab2b0` | |
| 35–37 | `cGraphicsEngine::SetFog`, `PostTrainVolumetricFog.fx` | `0x1809080a0` | |
| 44 | `cLightManager::vf40` (order, blend states), `cLightOcclusionVolume::DrawDeferred`; `DeferredOcclusionVolume.fx`, `OcclusionVolumeFns.fxh` | `0x18095cdf0`, `0x180952940` | the ambient light is multiplied in here |
| 45 | `cLightOcclusionVolume::UpdateMatrices` | `0x180952d00` | width, height, length +0x6C; fades +0x7C; corners at half the size |
| 46 | `cOcclusionVolumeComponent::ctor`, `vf8`, `Activate`, `UpdateLightVolume` | `0x1809c1020`, `0x1809c12e0`, `0x1809c1640`, `0x1809c1f60` | defaults, saved or blueprint values, creation |
| 48 | `RSLofter::cLofter::doLoft`, `AddTunnelRings`; `CrossSection_IsBumpOrTunnel` | `0x180a30260`, `0x180a32540`; `0x1809dcdd0` | the value of each ring; the 9 m; by "Tunnel" (or "Bump") in the shader's name |
| 48 | `Network::cNetworkGeometry::vf8` | `0x180a0fd90` | lofter vertex +100 to `TEXCOORD1` |
| Reflection | `cGraphicsEngine::vf7` | `0x180903e80` | loads `dev/cubemap.dds` |

## Open questions
- Which cull state the dome is drawn with. Its triangles face outwards in Direct3D terms as we read the model,
  yet it is seen from inside; the engine culls nothing.
- What shows below the dome's rim (the cleared target) and its colour.
- What the flag at `cGraphicsEngine` +432, switched off while the sky draws, changes.
- SilverLining: see the open points of silverlining.md.
- Capture or screenshot comparison of the whole chain.
- Location events (local storms): how they move and draw. Where lightning colour is set.
