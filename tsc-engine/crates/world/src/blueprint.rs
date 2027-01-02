//! What a scenery or track object is made of, read from its blueprint (spec: `formats/bin-blueprint.md`).

use crate::view::{View, read};
use crate::{BlueprintId, EmitterSpec, Error, PlatformPeople, WireKind};

/// What an object is made of, from its blueprint (spec: `bin-blueprint.md`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ObjectBlueprint {
    /// The class in the file, such as `cSceneryBlueprint`.
    pub class: String,
    /// The model, relative to `Assets`, with `\` between folders and no ending. There may be a
    /// number in brackets before the file name that is not part of it.
    pub geometry: Option<String>,
    /// The animation the object plays all the time (the first of a `cAnimSceneryRender`'s
    /// `AnimSet`), relative to `Assets` with no ending.
    pub animation: Option<String>,
    /// The `AnimSet` entries that scripts move by name: (`AnimationID`, the animation's path).
    pub named_animations: Vec<(String, String)>,
    /// Set if the object shows the time of day.
    pub clock: Option<Clock>,
    /// Sight lines stop at the model (`Pickable` is not `eFalse`).
    pub pickable: bool,
    /// It throws shadows (`CastsShadows` is not `eFalse`).
    pub casts: bool,
    /// The model is only seen from inside (`ViewType` `InternalView`).
    pub internal_view: bool,
    /// It is drawn by `cAnimObjectRender` and has animations: its nodes are found by the start of
    /// their names ([`Child::parent_node`]).
    pub animated_model: bool,
    /// The model is seen from inside and outside (`ViewType` `AllViews`).
    pub all_views: bool,
    /// Which rows of its three palettes the model has its colours from; `None` for any (−1). The
    /// first ones unless the blueprint is `Palettised`.
    pub palettes: [Option<u8>; 3],
    /// Set if the object is a point light, a spot light or a headlight.
    pub light: Option<LightSpec>,
    /// Set if the object is a particle emitter.
    pub emitter: Option<EmitterSpec>,
    /// Its own model has nodes that move, which also has the game treat all it stands in as
    /// something that does not stay put.
    pub moves: bool,
    pub children: Vec<Child>,
}

/// A light source's blueprint (spec: `lights.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct LightSpec {
    /// Where it shines: all round, or in a cone along the object's +Z axis.
    pub shape: LightShape,
    /// Beyond this many metres it has no effect.
    pub radius: f32,
    /// Red, green and blue.
    pub colour: [f32; 3],
    /// It is on from dusk to dawn by itself, and scripts need not switch it.
    pub day_night: bool,
    /// The texture it projects, relative to `Assets`, if it has one.
    pub projected_texture: Option<String>,
    /// A picture whose pixels, taken one after the other, are the colour of the light.
    pub anim_texture: Option<String>,
    /// The glare drawn at a headlight.
    pub flare: Option<FlareSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LightShape {
    Point,
    /// Angles in degrees across the whole cone: full strength inside `inner`, none beyond `outer`.
    Spot {
        outer: f32,
        inner: f32,
    },
}

/// The glare of a headlight (`cHeadLightFlareComponentBlueprint`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlareSpec {
    /// Textures relative to `Assets`.
    pub texture: String,
    /// Width and height in metres once far enough away.
    pub size: [f32; 2],
    /// The same at `fade_start`.
    pub start_size: [f32; 2],
    pub fade_start: f32,
    pub fade_end: f32,
    pub lens_texture: String,
    /// How many pictures the lens flare texture holds, side by side.
    pub lens_pictures: i32,
    pub lens_intensity: f32,
    /// How far in front of the lamp the glare is drawn, in metres.
    pub extrusion: f32,
    pub lens: Vec<LensGhost>,
}

/// One picture in a lens flare, which lies along the line from the light to the screen's centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LensGhost {
    pub picture: i32,
    pub scale: [f32; 2],
    pub offset: f32,
}

impl LightSpec {
    fn read(parts: &[View]) -> Option<Self> {
        let part = |class: &str| parts.iter().copied().find(|part| part.class() == class);
        let (light, point) = match part("cSpotLightComponentBlueprint") {
            Some(light) => (light, false),
            None => (part("cPointLightComponentBlueprint")?, true),
        };
        let colour = light.find("Colour").map_or([1.0; 3], |colour| {
            // The colour may be held one object down.
            let number = |name| {
                colour.find_f32(name).or_else(|| {
                    colour
                        .direct_objects()
                        .find_map(|inner| inner.find_f32(name))
                })
            };
            [
                number("Red").unwrap_or(1.0),
                number("Green").unwrap_or(1.0),
                number("Blue").unwrap_or(1.0),
            ]
        });
        let shape = if point {
            LightShape::Point
        } else {
            LightShape::Spot {
                outer: light.find_f32("Phi").unwrap_or(45.0),
                inner: light.find_f32("Theta").unwrap_or(30.0),
            }
        };
        let text = |view: View, field| {
            view.find_text(field)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        let flare = part("cHeadLightFlareComponentBlueprint").map(|flare| {
            let number = |name| flare.find_f32(name).unwrap_or(0.0);
            FlareSpec {
                texture: text(flare, "FlareTextureID").unwrap_or_default(),
                size: [number("FlareSizeX"), number("FlareSizeY")],
                start_size: [number("FlareStartSizeX"), number("FlareStartSizeY")],
                fade_start: number("FadeStartDistance"),
                fade_end: number("FadeEndDistance"),
                lens_texture: text(flare, "LensFlareTextureID").unwrap_or_default(),
                lens_pictures: flare.find_i32("NumFlareTextures").unwrap_or(1).max(1),
                lens_intensity: number("LensFlareIntensity"),
                extrusion: number("ExtrusionOffset"),
                lens: flare
                    .objects("LensFlare")
                    .map(|ghost| LensGhost {
                        picture: ghost.find_i32("ImageIndex").unwrap_or(0),
                        scale: [
                            ghost.find_f32("LensScaleX").unwrap_or(1.0),
                            ghost.find_f32("LensScaleY").unwrap_or(1.0),
                        ],
                        offset: ghost.find_f32("LensOffset").unwrap_or(0.0),
                    })
                    .collect(),
            }
        });
        Some(Self {
            shape,
            radius: light.find_f32("Radius").unwrap_or(10.0),
            colour,
            // On in the game's own constructor, and older files do not have the field.
            day_night: light.find_flag("DayNightCycle").unwrap_or(true),
            projected_texture: text(light, "ProjectedTexture"),
            anim_texture: text(light, "AnimTexture"),
            flare,
        })
    }
}

/// How an object shows the time of day.
#[derive(Debug, Clone, PartialEq)]
pub enum Clock {
    /// The hour, minute and (if there is one) second hands' animations, in that order.
    Analog(Vec<String>),
    /// Digits drawn from the named texture sets.
    Digital,
}

/// An object attached to another.
#[derive(Debug, Clone, PartialEq)]
pub struct Child {
    /// The name scripts use to address this object with calls such as `SetText`.
    pub name: String,
    pub blueprint: BlueprintId,
    /// From the child to its parent. Row vectors with the translation last, which is the same
    /// memory order as column vectors stored by column.
    pub matrix: [f32; 16],
    /// The node of the parent's model that it stands on, and `matrix` counts from, if there is one
    /// with this name (`ParentNodeName`).
    pub parent_node: Option<String>,
}

/// The palette rows of a render component's blueprint (IDA: `cSceneryRender::preSetup`).
fn palette_rows(render: Option<View>) -> [Option<u8>; 3] {
    let Some(render) = render.filter(|part| part.find_text("Palettised") == Some("eTrue")) else {
        return [Some(0); 3];
    };
    ["Palette0Index", "Palette1Index", "Palette2Index"].map(|field| match render.find_i32(field) {
        None | Some(-1) => None,
        // The game keeps the lowest byte.
        Some(row) => Some(row.to_le_bytes()[0]),
    })
}

impl ObjectBlueprint {
    pub fn read(bytes: &[u8]) -> Result<Self, Error> {
        read(bytes, |root| {
            let object = root.expect("cBlueprintLoader")?.object("Blueprint")?;
            // The fields that hold these parts have different names in some classes.
            let parts = || object.direct_objects().flat_map(View::direct_objects);
            // A level crossing's own model is the editor's marker; its children are what shows.
            let marker = object.class() == "cLevelCrossingBlueprint";
            let geometry = parts()
                .filter(|_| !marker)
                // The model of an editor render part is what only the editor shows, such as the
                // camera icon where a scenario places a cinematic camera.
                .filter(|part| part.class() != "cEditorSceneryRenderBlueprint")
                .find_map(|part| part.find_text("GeometryID"))
                .filter(|name| !name.is_empty())
                .map(str::to_owned);
            let animations = parts()
                .flat_map(|part| part.objects("AnimSet"))
                .filter_map(|auto| auto.find_text("AnimationName"));
            let clock = match object.class() {
                "cAnalogClockBlueprint" => {
                    Some(Clock::Analog(animations.map(str::to_owned).collect()))
                }
                "cDigitalClockBlueprint" => Some(Clock::Digital),
                _ => None,
            };
            // A clock's animations are set from the time, not played.
            // Only a `cAnimSceneryRender` plays by itself (IDA: `cAutoAnimation`). The others
            // are moved by scripts, or by the points for a junction lever.
            let animation = parts()
                .filter(|part| part.class() == "cAnimSceneryRenderBlueprint")
                .flat_map(|part| part.objects("AnimSet"))
                .filter_map(|auto| auto.find_text("AnimationName"))
                .find(|name| !name.is_empty() && clock.is_none())
                .map(str::to_owned);
            let internal_view =
                parts().any(|part| part.find_text("ViewType") == Some("InternalView"));
            let pickable = !parts().any(|part| part.find_text("Pickable") == Some("eFalse"));
            // ASSUMPTION(Q167): this is what decides it.
            let casts = !parts().any(|part| part.find_text("CastsShadows") == Some("eFalse"));
            let all_views = parts().any(|part| part.find_text("ViewType") == Some("AllViews"));
            let named_animations = parts()
                .flat_map(|part| part.objects("AnimSet"))
                .filter_map(|animation| {
                    let id = animation.find_text("AnimationID")?;
                    let path = animation.find_text("AnimationName")?;
                    (!id.is_empty() && !path.is_empty()).then(|| (id.to_owned(), path.to_owned()))
                })
                .collect();
            // The game makes the part that moves nodes only if there is an animation (0x1808edfc0).
            let animated_model = parts().any(|part| {
                part.class() == "cAnimObjectRenderBlueprint"
                    && part.objects("AnimSet").next().is_some()
            });
            let render = parts().find(|part| part.has("Palettised"));
            let palettes = palette_rows(render);
            let all_parts: Vec<View> = parts().collect();
            let light = LightSpec::read(&all_parts);
            let emitter = EmitterSpec::read(&all_parts);
            let moves =
                animated_model || parts().any(|part| part.class() == "cAnimSceneryRenderBlueprint");
            let children = parts()
                .filter(|part| part.class() == "cEntityContainerBlueprint")
                .flat_map(|container| container.objects("Children"))
                .filter_map(|child| {
                    Some(Child {
                        name: child.find_text("ChildName").unwrap_or_default().to_owned(),
                        blueprint: BlueprintId::find(child, "BlueprintID")?,
                        // RailWorks omits the matrix values when a child stands at its parent's
                        // origin. Those children still need to be loaded (notably `ExtNumbers`).
                        matrix: child.find_floats("Matrix").unwrap_or([
                            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
                            0.0, 1.0,
                        ]),
                        parent_node: child
                            .find_text("ParentNodeName")
                            .filter(|name| !name.is_empty())
                            .map(str::to_owned),
                    })
                })
                .collect();
            Ok(Self {
                class: object.class().to_owned(),
                geometry,
                animation,
                named_animations,
                clock,
                internal_view,
                animated_model,
                pickable,
                casts,
                all_views,
                palettes,
                light,
                emitter,
                moves,
                children,
            })
        })
    }

    /// The children the game makes, numbered as `StaticChildrenMatrix` has them: none of a
    /// blueprint that is not installed (`installed`), nor of the object's own, `own`
    /// (IDA `cEntityContainer::vf8` 0x1806f2d00).
    pub fn made_children<'a>(
        &'a self,
        own: &'a BlueprintId,
        installed: impl Fn(&BlueprintId) -> bool + 'a,
    ) -> impl Iterator<Item = (usize, &'a Child)> {
        self.children
            .iter()
            .filter(move |child| child.blueprint != *own && installed(&child.blueprint))
            .enumerate()
    }

    /// Whether the object only shows in the editor. The model of a sound, light or particle
    /// emitter is the marker the editor shows for it.
    pub fn is_editor_only(&self) -> bool {
        matches!(
            self.class.as_str(),
            "cAssetBlockBlueprint"
                | "cCollisionVolumeBlueprint"
                | "cEmitterBlueprint"
                | "cHeadLightBlueprint"
                | "cOcclusionVolumeBlueprint"
                | "cPlatformGateBlueprint"
                | "cPointLightBlueprint"
                | "cPortalBlueprint"
                | "cSoundBlueprint"
                | "cSpotLightBlueprint"
                | "cTrackMarkerBlueprint"
        )
    }
}

/// What is drawn along a ribbon (spec: `track.md`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SectionBlueprint {
    /// The cross-section file, relative to `Assets`, with `\` between folders and no ending.
    /// `None` for pieces that are models, such as road junctions.
    pub cross_section: Option<String>,
    pub editor_only: bool,
    /// The track sound blueprint where the ribbon names none (`DefaultBedRumbleSound`).
    pub default_rumble: Option<BlueprintId>,
    /// The cross-section used in junctions: ballast without sleepers, and one rail.
    pub junction_section: Option<String>,
    /// Track in a tunnel (`isTunnel`).
    pub tunnel: bool,
    /// `JunctionProperties`, on track.
    pub junction: Option<JunctionProperties>,
    /// Which wire a loft of catenary curves is (`SpecialCurve`).
    pub wire: WireKind,
    /// A platform (`cPlatformSectionBlueprint`): the doors open towards it.
    pub platform: bool,
    /// Its people, if it is a platform with any.
    pub people: Option<PlatformPeople>,
    /// The models that stand along it.
    pub standing: StandingModels,
}

/// The models a section puts along its ribbon, such as the arches of a viaduct or the posts of a
/// fence (spec: `track.md`, "Models along a section").
#[derive(Debug, Clone, PartialEq)]
pub struct StandingModels {
    /// `StartGeometryBPID`, `MiddleGeometryBPID` and `EndGeometryBPID`.
    pub start: Option<BlueprintId>,
    pub middle: Option<BlueprintId>,
    pub end: Option<BlueprintId>,
    /// Whether the one at the start faces back (`RotateEndGeometry`).
    pub start_faces_back: bool,
    /// Metres from one to the next (`PopulationFrequency`). 0 for only one at each end.
    pub spacing: f32,
    /// Whether it also has a start and an end where another section goes on
    /// (`CapIfSectionTypeChange`).
    pub ends_at_change: bool,
}

impl Default for StandingModels {
    fn default() -> Self {
        Self {
            start: None,
            middle: None,
            end: None,
            // As in the original, for the older blueprints that do not say.
            start_faces_back: true,
            spacing: 0.0,
            ends_at_change: false,
        }
    }
}

impl StandingModels {
    fn read(render: View) -> Self {
        let model = |field| BlueprintId::find(render, field).filter(|id| !id.path.is_empty());
        Self {
            start: model("StartGeometryBPID"),
            middle: model("MiddleGeometryBPID"),
            end: model("EndGeometryBPID"),
            start_faces_back: render.find_text("RotateEndGeometry") != Some("eFalse"),
            spacing: render.find_f32("PopulationFrequency").unwrap_or(0.0),
            ends_at_change: render.find_text("CapIfSectionTypeChange") == Some("eTrue"),
        }
    }
}

/// How a track section's junctions are built.
#[derive(Debug, Clone, PartialEq)]
pub struct JunctionProperties {
    pub rail_width: f32,
    /// How far a check rail is set in from the middle of the running rail.
    pub check_rail_indent: f32,
    /// Metres of check or wing rail either side of a vee.
    pub guard_rail_length: f32,
    /// Metres of each flared end of one, and how far it opens.
    pub guard_rail_ext_length: f32,
    pub guard_rail_ext_offset: f32,
    /// Metres between timbers.
    pub sleeper_pitch: f32,
    /// How far a timber reaches past an outer rail.
    pub sleeper_overhang: f32,
    /// Half the width of a timber.
    pub sleeper_width: f32,
    pub sleeper_max_length: f32,
    /// A texture name with its folder, as in a cross-section.
    pub sleeper_texture: String,
    /// The part of the texture that is one timber: along it, then across it.
    pub sleeper_u: [f32; 2],
    pub sleeper_v: [f32; 2],
}

impl JunctionProperties {
    fn read(element: View) -> Option<Self> {
        let number = |name| element.find_f32(name);
        Some(Self {
            rail_width: number("RailWidth")?,
            check_rail_indent: number("CheckRailIndent").unwrap_or(0.07),
            guard_rail_length: number("GuardRailLength").unwrap_or(1.5),
            guard_rail_ext_length: number("GuardRailExtLength").unwrap_or(0.25),
            guard_rail_ext_offset: number("GuardRailExtOffset").unwrap_or(0.1),
            sleeper_pitch: number("SleeperPitch")?,
            sleeper_overhang: number("SleeperGaugeExt")?,
            sleeper_width: number("SleeperWidth")?,
            sleeper_max_length: number("SleeperMaxLength")?,
            sleeper_texture: element.find_text("SleeperTextureID")?.to_owned(),
            sleeper_u: [number("SleeperMinU")?, number("SleeperMaxU")?],
            sleeper_v: [number("SleeperMinV")?, number("SleeperMaxV")?],
        })
    }
}

impl SectionBlueprint {
    pub fn read(bytes: &[u8]) -> Result<Self, Error> {
        read(bytes, |root| {
            let object = root.expect("cBlueprintLoader")?.object("Blueprint")?;
            let default_rumble = BlueprintId::find(object, "DefaultBedRumbleSound");
            let platform = object.class() == "cPlatformSectionBlueprint";
            let people = PlatformPeople::read(object).filter(|_| platform);
            let Some(render) = object.find("Render") else {
                return Ok(Self {
                    platform,
                    people,
                    default_rumble,
                    tunnel: object.flag("isTunnel"),
                    ..Self::default()
                });
            };
            Ok(Self {
                platform,
                people,
                cross_section: render
                    .find_text("CrossSectionID")
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
                editor_only: render.find_text("EditorOnly") == Some("eTrue"),
                default_rumble,
                junction_section: render
                    .find_text("CrossSectionCapID")
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
                tunnel: object.flag("isTunnel"),
                junction: object
                    .find("JunctionProperties")
                    .and_then(JunctionProperties::read),
                wire: match render.find_text("SpecialCurve") {
                    Some("eCatenary") => WireKind::Contact,
                    _ => WireKind::Hanging,
                },
                standing: StandingModels::read(render),
            })
        })
    }
}

/// What a stretch of track sounds like (`cTrackSoundBlueprint`): the rail joints and the reverb.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrackSoundBlueprint {
    /// `DistancebetweenJoints`, metres. 0 for none.
    pub joint_distance: f32,
    /// `JunctionClatterDistance`, metres.
    pub clatter_distance: f32,
    /// The `cReverbEffectBlueprint` that holds there, if any.
    pub reverb: Option<BlueprintId>,
}

impl TrackSoundBlueprint {
    pub fn read(bytes: &[u8]) -> Result<Self, Error> {
        read(bytes, |root| {
            let object = root.expect("cBlueprintLoader")?.object("Blueprint")?;
            Ok(Self {
                joint_distance: object.find_f32("DistancebetweenJoints").unwrap_or(0.0),
                clatter_distance: object.find_f32("JunctionClatterDistance").unwrap_or(0.0),
                reverb: BlueprintId::find(object, "ReverbEffect"),
            })
        })
    }
}

/// `cSoundComponentBlueprint::eSoundComponentType`, with the game's numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoundPlace {
    Ambient = 0,
    /// Heard at the camera while it is in this vehicle's cab.
    Cab = 1,
    /// Heard at the camera while it is in this vehicle's passenger view.
    Passenger = 2,
    /// Heard from where it sits on the vehicle.
    #[default]
    RailVehicle = 3,
}

/// A sound blueprint (`cSoundBlueprint`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundBlueprint {
    /// The sound control file: `ProxyName`, relative to `Assets` with `\` between folders and no
    /// ending (spec: `sound.md`).
    pub proxy: String,
    pub place: SoundPlace,
}

/// A sound blueprint, or `None` for other classes and for one with no control file.
pub fn read_sound_blueprint(bytes: &[u8]) -> Result<Option<SoundBlueprint>, Error> {
    read(bytes, |root| {
        let object = root.expect("cBlueprintLoader")?.object("Blueprint")?;
        let Some(component) = Some(object)
            .filter(|object| object.class() == "cSoundBlueprint")
            .and_then(|object| object.find("SoundComponent"))
        else {
            return Ok(None);
        };
        let place = match component.find_text("Type") {
            Some("Ambient") => SoundPlace::Ambient,
            Some("Cab") => SoundPlace::Cab,
            Some("Passenger") => SoundPlace::Passenger,
            _ => SoundPlace::RailVehicle,
        };
        Ok(component
            .find_text("ProxyName")
            .filter(|name| !name.is_empty())
            .map(|proxy| SoundBlueprint {
                proxy: proxy.to_owned(),
                place,
            }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::floats;

    #[test]
    fn only_children_the_game_makes_are_numbered() {
        let id = |path: &str| BlueprintId {
            path: path.to_owned(),
            ..BlueprintId::default()
        };
        let object = ObjectBlueprint {
            children: ["own", "missing", "lamp", "horn"]
                .map(|path| Child {
                    name: path.to_owned(),
                    blueprint: id(path),
                    matrix: [0.0; 16],
                    parent_node: None,
                })
                .into(),
            ..ObjectBlueprint::default()
        };
        let own = id("own");
        let made = object.made_children(&own, |id| id.path != "missing");
        let made: Vec<_> = made.map(|(at, child)| (at, &*child.name)).collect();
        assert_eq!(made, [(0, "lamp"), (1, "horn")]);
    }

    #[test]
    fn parts_are_found_whatever_their_fields_are_called() {
        let id = |path: &str| {
            format!(
                "<BlueprintID><a><BlueprintSetID><b><Provider>P</Provider><Product>Q</Product>\
                 </b></BlueprintSetID><BlueprintID>{path}</BlueprintID></a></BlueprintID>"
            )
        };
        let matrix: Vec<f32> = (0..16u8).map(f32::from).collect();
        let xml = format!(
            r#"<cBlueprintLoader xmlns:d="http://www.kuju.com/TnT/2003/Delta"><Blueprint>
            <cSignalBlueprint>
                <_object><cSceneryRenderBlueprint><GeometryID>P\Q\[00]Post</GeometryID>
                <CastsShadows d:type="cDeltaString">eTrue</CastsShadows>
                <Palettised d:type="cDeltaString">eTrue</Palettised>
                <Palette0Index d:type="sInt32">-1</Palette0Index>
                <Palette1Index d:type="sInt32">3</Palette1Index>
                </cSceneryRenderBlueprint></_object>
                <_container><cEntityContainerBlueprint><Children>
                    <c>{}{}<ParentNodeName>seat</ParentNodeName></c><c>{}</c>
                </Children></cEntityContainerBlueprint></_container>
            </cSignalBlueprint></Blueprint></cBlueprintLoader>"#,
            id("lamp.xml"),
            floats("Matrix", &matrix),
            id(""),
        );
        let blueprint = ObjectBlueprint::read(xml.as_bytes()).unwrap();
        assert_eq!(blueprint.class, "cSignalBlueprint");
        assert_eq!(blueprint.palettes, [None, Some(3), None]);
        let plain = xml.replace(">eTrue</Palettised>", ">eFalse</Palettised>");
        let plain = ObjectBlueprint::read(plain.as_bytes()).unwrap();
        assert_eq!(plain.palettes, [Some(0); 3]);
        let dark = xml.replace(">eTrue</CastsShadows>", ">eFalse</CastsShadows>");
        let dark = ObjectBlueprint::read(dark.as_bytes()).unwrap();
        assert!(blueprint.casts && !dark.casts);
        assert_eq!(blueprint.geometry.as_deref(), Some(r"P\Q\[00]Post"));
        assert_eq!(blueprint.children.len(), 1);
        assert_eq!(blueprint.children[0].blueprint.path, "lamp.xml");
        assert_eq!(blueprint.children[0].matrix[13], 13.0);
        assert_eq!(blueprint.children[0].parent_node.as_deref(), Some("seat"));
        assert!(!blueprint.is_editor_only());
    }

    #[test]
    fn a_road_junction_has_a_model_beside_its_section() {
        let xml = r#"<cBlueprintLoader xmlns:d="http://www.kuju.com/TnT/2003/Delta"><Blueprint>
            <cFixedNetworkBlueprint>
                <Render><cSectionRenderBlueprint><CrossSectionID></CrossSectionID>
                </cSectionRenderBlueprint></Render>
                <_object><cAnimObjectRenderBlueprint><GeometryID>P\Q\[00]T</GeometryID>
                </cAnimObjectRenderBlueprint></_object>
            </cFixedNetworkBlueprint></Blueprint></cBlueprintLoader>"#;
        let object = ObjectBlueprint::read(xml.as_bytes()).unwrap();
        assert_eq!(object.geometry.as_deref(), Some(r"P\Q\[00]T"));
        assert!(!object.is_editor_only());
        // Nothing is swept along its arms.
        let section = SectionBlueprint::read(xml.as_bytes()).unwrap();
        assert_eq!(section.cross_section, None);
    }

    #[test]
    fn an_editor_render_model_is_not_drawn() {
        let xml = r#"<cBlueprintLoader><Blueprint><cCinematicCameraBlueprint>
            <RenderComponent><cEditorSceneryRenderBlueprint>
            <GeometryID>P\Q\[00]icon_camera</GeometryID>
            </cEditorSceneryRenderBlueprint></RenderComponent>
            </cCinematicCameraBlueprint></Blueprint></cBlueprintLoader>"#;
        let blueprint = ObjectBlueprint::read(xml.as_bytes()).unwrap();
        assert_eq!(blueprint.geometry, None);
    }

    #[test]
    fn sections_name_their_outline() {
        let read = |render: &str| {
            let xml = format!(
                r#"<cBlueprintLoader xmlns:d="http://www.kuju.com/TnT/2003/Delta"><Blueprint>
                <cTrackSectionBlueprint>{render}</cTrackSectionBlueprint></Blueprint>
                </cBlueprintLoader>"#
            );
            SectionBlueprint::read(xml.as_bytes()).unwrap()
        };
        let section = read(
            r"<Render><cSectionRenderBlueprint><CrossSectionID>P\Q\Track</CrossSectionID>
            <EditorOnly>eTrue</EditorOnly></cSectionRenderBlueprint></Render>",
        );
        assert_eq!(section.cross_section.as_deref(), Some(r"P\Q\Track"));
        assert!(section.editor_only);
        assert_eq!(read(""), SectionBlueprint::default());
    }

    #[test]
    fn a_headlight_has_a_cone_a_colour_and_a_glare() {
        let xml = r#"<cBlueprintLoader xmlns:d="http://www.kuju.com/TnT/2003/Delta"><Blueprint>
            <cHeadLightBlueprint>
                <RenderComponent><cEditorSceneryRenderBlueprint><GeometryID></GeometryID>
                </cEditorSceneryRenderBlueprint></RenderComponent>
                <LightComponent><cSpotLightComponentBlueprint>
                    <Radius d:type="sFloat32">50</Radius>
                    <Phi d:type="sFloat32">15</Phi><Theta d:type="sFloat32">10</Theta>
                    <Colour><cHcColour><Red d:type="sFloat32">0.8</Red>
                        <Green d:type="sFloat32">0.9</Green><Blue d:type="sFloat32">1</Blue>
                    </cHcColour></Colour>
                    <DayNightCycle d:type="bool">0</DayNightCycle>
                </cSpotLightComponentBlueprint></LightComponent>
                <HeadLightFlareComponent><cHeadLightFlareComponentBlueprint>
                    <FlareTextureID>P\Q\[00]flare</FlareTextureID>
                    <FlareSizeX d:type="sFloat32">0.75</FlareSizeX>
                    <FlareSizeY d:type="sFloat32">0.5</FlareSizeY>
                    <FadeEndDistance d:type="sFloat32">30</FadeEndDistance>
                    <NumFlareTextures d:type="sInt32">4</NumFlareTextures>
                    <LensFlare><cHeadLightFlareComponentBlueprint-sLensFlare>
                        <ImageIndex d:type="sInt32">2</ImageIndex>
                        <LensScaleX d:type="sFloat32">0.2</LensScaleX>
                        <LensOffset d:type="sFloat32">0.25</LensOffset>
                    </cHeadLightFlareComponentBlueprint-sLensFlare></LensFlare>
                </cHeadLightFlareComponentBlueprint></HeadLightFlareComponent>
            </cHeadLightBlueprint></Blueprint></cBlueprintLoader>"#;
        let blueprint = ObjectBlueprint::read(xml.as_bytes()).unwrap();
        // Its model is a marker, but its light shines.
        assert!(blueprint.is_editor_only());
        let light = blueprint.light.unwrap();
        assert_eq!(
            light.shape,
            LightShape::Spot {
                outer: 15.0,
                inner: 10.0
            }
        );
        assert_eq!(light.radius, 50.0);
        assert_eq!(light.colour, [0.8, 0.9, 1.0]);
        assert!(!light.day_night);
        let flare = light.flare.unwrap();
        assert_eq!(flare.texture, r"P\Q\[00]flare");
        assert_eq!(flare.size, [0.75, 0.5]);
        assert_eq!(flare.fade_end, 30.0);
        assert_eq!(flare.lens_pictures, 4);
        assert_eq!(flare.lens.len(), 1);
        assert_eq!(flare.lens[0].picture, 2);
        assert_eq!(flare.lens[0].offset, 0.25);
    }

    #[test]
    fn a_light_that_does_not_say_is_off_by_day() {
        let day_night = |field: &str| {
            let xml = format!(
                r#"<cBlueprintLoader xmlns:d="http://www.kuju.com/TnT/2003/Delta"><Blueprint>
                <cPointLightBlueprint><LightComponent><cPointLightComponentBlueprint>{field}
                </cPointLightComponentBlueprint></LightComponent></cPointLightBlueprint>
                </Blueprint></cBlueprintLoader>"#
            );
            let blueprint = ObjectBlueprint::read(xml.as_bytes()).unwrap();
            blueprint.light.unwrap().day_night
        };
        assert!(day_night(""));
        assert!(!day_night(
            r#"<DayNightCycle d:type="bool">0</DayNightCycle>"#
        ));
    }

    #[test]
    fn a_viaduct_names_the_models_along_it() {
        let id = |field: &str, path: &str| {
            format!(
                r#"<{field}><iBlueprintLibrary-cAbsoluteBlueprintID>
                    <BlueprintSetID><iBlueprintLibrary-cBlueprintSetID>
                        <Provider d:type="cDeltaString">P</Provider>
                        <Product d:type="cDeltaString">Q</Product>
                    </iBlueprintLibrary-cBlueprintSetID></BlueprintSetID>
                    <BlueprintID d:type="cDeltaString">{path}</BlueprintID>
                </iBlueprintLibrary-cAbsoluteBlueprintID></{field}>"#
            )
        };
        let xml = format!(
            r#"<cBlueprintLoader xmlns:d="http://www.kuju.com/TnT/2003/Delta"><Blueprint>
            <cLoftSectionBlueprint><Render><cSectionRenderBlueprint>
                <CrossSectionID d:type="cDeltaString">P\Q\invisible</CrossSectionID>
                {}{}
                <PopulationFrequency d:type="sFloat32">23.97</PopulationFrequency>
            </cSectionRenderBlueprint></Render></cLoftSectionBlueprint>
            </Blueprint></cBlueprintLoader>"#,
            id("StartGeometryBPID", ""),
            id("MiddleGeometryBPID", "Arch.xml"),
        );
        let standing = SectionBlueprint::read(xml.as_bytes()).unwrap().standing;
        assert_eq!(standing.start, None);
        assert_eq!(standing.middle.unwrap().path, "Arch.xml");
        assert_eq!(standing.spacing, 23.97);
        assert!(standing.start_faces_back && !standing.ends_at_change);
    }

    #[test]
    fn a_point_light_that_follows_the_day_has_no_cone() {
        let xml = r#"<cBlueprintLoader xmlns:d="http://www.kuju.com/TnT/2003/Delta"><Blueprint>
            <cPointLightBlueprint>
                <LightComponent><cPointLightComponentBlueprint>
                    <Radius d:type="sFloat32">10</Radius>
                    <DayNightCycle d:type="bool">1</DayNightCycle>
                </cPointLightComponentBlueprint></LightComponent>
            </cPointLightBlueprint></Blueprint></cBlueprintLoader>"#;
        let light = ObjectBlueprint::read(xml.as_bytes())
            .unwrap()
            .light
            .unwrap();
        assert_eq!(light.shape, LightShape::Point);
        assert!(light.day_night);
        assert_eq!(light.colour, [1.0; 3]);
        assert!(light.flare.is_none());
    }
}
