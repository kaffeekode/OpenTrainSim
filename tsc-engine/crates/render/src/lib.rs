//! Draws models and ground with `wgpu`. Knows nothing about the simulation.
//!
//! World positions are `f64` and everything is moved next to the camera before it becomes
//! `f32`, so drawing is as exact far from the world origin as it is near it.
//! Colours are lit as they are stored, without converting from sRGB, as the original does.

mod camera;
mod clouds;
mod clusters;
mod detail;
mod flora;
mod ground;
mod lamp;
mod levels;
mod memory;
mod model;
mod overlay;
mod pick;
mod precipitation;
mod renderer;
mod shade;
mod shadow;
mod sky;
mod smoke;
mod stages;
mod texture;
mod water;
mod windscreen;

pub use camera::Camera;
pub use clouds::{CloudArt, CloudLayer, CloudLook};
pub use detail::Detail;
pub use flora::{Meadow, Tuft};
pub use ground::{
    Ground, GroundCut, GroundLoader, GroundPictures, GroundPoint, GroundTile, GroundTileData,
    GroundTileLayer,
};
pub use lamp::{Cone, Flare, FlareArt, Ghost, Lamp};
pub use memory::{FrameCounts, MemoryReport};
pub use model::{GpuModel, NodePose, Nodes, Placement, WIRE_SHADER};
pub use overlay::{Font, Image, Overlay};
pub use pick::PickMesh;
pub use precipitation::{Drop, DropKind, DropLight, MAX_KINDS, Precipitation};
pub use renderer::{
    AmbientOcclusion, Antialiasing, Batch, Environment, Grove, Light, REQUIRED_FEATURES, Renderer,
    Scene, Stills, Uploader, emptied, most_samples,
};
pub use shade::Shade;
pub use shadow::ShadowLevel;
pub use sky::{Dome, OpenSky, OpenSkyArt, Sky, SkySprite, Star};
pub use smoke::{Puff, PuffArt, PuffGroup, PuffLight, Smoke};
pub use texture::GpuTexture;
pub use water::Water;
pub use windscreen::{GlassPane, GlassStep, PANES};
