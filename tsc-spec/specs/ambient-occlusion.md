# Ambient occlusion

Status: draft (static: the installed shaders and the code that feeds them; no capture, no picture compared)
Related Lua API: none
Evidence: `GameManagerVC64.dll`; `dev/Shaders/DeferredDirectional.fx`, `LoftTunnel*.fx`; `Languages/en.lan`

## Purpose
How surfaces that are near each other keep some of the ambient light off: corners, the foot of a wall and the gaps
between parts of a vehicle are a little darker. The setting is "Ambient Occlusion", Ctrl + Shift + F2.

## Levels
`SSAOEnabled` in the player profile (option 57, a whole number). **The default is 0, off.**

| Value | On | Bias mode given to the shader | Bias b at z metres ahead |
|---|---|---|---|
| 0 | no | 0 | - |
| 1 | yes | 0 | 0.5 |
| 2 | yes | 2 | 0.25 up to 10 m, then 0.25 + 1.25 · min((z − 10) / 100, 1) |
| 3 | yes | 1 | 0.25 |

## Behaviour
1. It is worked out in the pass that adds the sun or moon and the ambient light to the G-buffer, so it needs Deferred
   Mode (TSX). Each pixel does it anew at the full size of the scene; the result is not smoothed.
2. **Samples.** 16 for each pixel, from the depths: 4 directions at right angles, turned and mirrored by a 64 × 64
   picture of random directions that is repeated over the screen. Each direction has a sample at ¼ and ¾ of the radius,
   and turned by another 45° at ½ and 1.
3. **Radius.** 0.0625 / z as a part of the picture's width and of its height alike. In space that is about 0.1 m at every
   distance. There is no upper limit: half a metre ahead it is an eighth of the picture. Places outside the picture are
   moved to its edge.
4. **One sample** at the vector v from the pixel's place, with the surface's normal n (from the G-buffer, so with
   normal maps) and the bias b:
   2.5 · max(0, n · v / |v| − b) / (1 + 0.25 · |v|), |v| in metres.
   Nothing else limits how far off the thing in front may be, so near things have a faint dark rim on what is behind them.
5. **Occlusion** o is the mean of the 16, held within 0 to 1.
6. **With a light map** or another occlusion in the material (fourth channel of the third buffer), the larger of the two counts.
7. **What it takes away.** The ambient light is multiplied by 1 − o. Sunlight, highlights and reflections stay, and so does
   all that later passes add: lamps, and everything drawn after the lighting, such as glass, water and particles.
   In the lining of tunnels (the three `LoftTunnel` shaders) the sunlight and its highlights are multiplied too.
8. **Without it** are the sky, unlit surfaces, and those without a normal of their own, which turn to the camera (plants).

## IDA references
| Rule | Function | Address | What is there |
|---|---|---|---|
| Levels | `cPlayerProfile`, default values | 0x18089BF87 | Sets `SSAOEnabled` to 0 (setter in slot +0x860, getter +0x858) |
| Levels | option table | 0x181640620 | The name `SSAOEnabled` with its reader and writer |
| Levels | `cLightManager::vf9`, `vf10` | 0x18095B310, 0x18095B340 | Read and write option 0x39 (57) |
| Levels | `cLightManager::vf11` | 0x18095B370 | From the level to the bias mode |
| 1 | the pass's shader values | 0x180953EA1 to 0x180953F03 | `SSAO_ENABLED` if the level is above 0, and `SSAO_BIAS` |

## Open questions
- What the menu calls the levels, and whether it offers all of them.
- What Ctrl + Shift + F2 does at levels 2 and 3.
- Nothing is checked against the running game.
