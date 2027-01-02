//! Which materials throw a shadow of the sun, and how (spec: `environment.md`, "Shadows of the sun").

use assets::AlphaBlend;

use super::{Look, Mark, PipelineKey, Shape, Stage};

/// How a draw gets into the shadow maps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Cast {
    pub shape: CastShape,
    pub test: CastTest,
}

/// How its corners are placed there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CastShape {
    Mesh,
    Skinned,
    /// What turns to the camera turns to the light here.
    Facing,
}

/// Which of its pixels throw a shadow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CastTest {
    All,
    /// Those that the material's own test leaves.
    Material,
    /// Those with an alpha over a half.
    Half,
}

impl Cast {
    /// That of a material, by its `shader` in lower case. `None` if it throws none: in the game only
    /// shaders with a technique for depths do.
    pub fn of(shader: &str, key: &PipelineKey, stage: Stage) -> Option<Self> {
        // What is added to the picture is light. The older materials have no such technique.
        if matches!(key.blend, AlphaBlend::Add | AlphaBlend::Subtract) || key.look == Look::Stages {
            return None;
        }
        // A decal lies on what throws the same shadow.
        if matches!(stage, Stage::Decal | Stage::Wire | Stage::Glass) {
            return None;
        }
        let shape = match key.shape {
            Shape::Mesh | Shape::Plant => CastShape::Mesh,
            Shape::Skinned => CastShape::Skinned,
            // See D07: in the game these throw none. Those that are not lit are the glow of lamps.
            Shape::FacingCamera if key.look == Look::Lit => CastShape::Facing,
            Shape::FacingCamera | Shape::AroundAxis | Shape::Wire => return None,
        };
        let name = shader.strip_suffix(".fx").unwrap_or(shader);
        let test = if key.blend == AlphaBlend::Blend || key.look == Look::Glass {
            // ASSUMPTION(Q166): the game has this for glass and for lofts that blend.
            CastTest::Half
        } else if key.look == Look::Palettes || name == "trainspecenvmask" || !key.cut_out {
            CastTest::All
        } else {
            CastTest::Material
        };
        Some(Self { shape, test })
    }

    /// A key whose buffers are laid out as the shaders for the maps want them.
    pub fn mesh_key(self) -> PipelineKey {
        PipelineKey {
            look: Look::Lit,
            shape: match self.shape {
                CastShape::Mesh => Shape::Mesh,
                CastShape::Skinned => Shape::Skinned,
                CastShape::Facing => Shape::FacingCamera,
            },
            blend: AlphaBlend::None,
            depth_write: true,
            two_sided: true,
            cut_out: false,
            mark: Mark::Ignore,
            pass: 0,
            forward: false,
            faded: false,
        }
    }
}
