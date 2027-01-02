//! What is drawn of the vehicles, sorted by model.

use super::*;

/// A model with where each copy stands, how its nodes are posed, and whether they throw shadows.
type Copies<'a> = (
    Arc<GpuModel>,
    Vec<Placement>,
    Vec<Option<&'a NodePose>>,
    bool,
);

/// From a child of a vehicle to the vehicle. `matrix` counts from the node called `parent_node` of
/// the vehicle's model ([`render::Nodes::find_parent`]), where that is now, or from the vehicle itself if there is none.
pub(super) fn to_vehicle(
    matrix: Mat4,
    parent_node: Option<&str>,
    animated: bool,
    vehicle: Option<(&render::Nodes, Option<&NodePose>)>,
) -> Mat4 {
    let on_node = parent_node.zip(vehicle).and_then(|(name, (nodes, pose))| {
        let node = nodes.find_parent(name, animated)?;
        Some(nodes.node_matrix(Some(node), pose) * matrix)
    });
    on_node.unwrap_or(matrix)
}

/// Models with where each copy stands and how its nodes are posed.
#[derive(Default)]
pub struct Drawn<'a> {
    models: Vec<Copies<'a>>,
    /// Where in `models` each is.
    known: HashMap<(*const GpuModel, bool), usize>,
}

impl<'a> Drawn<'a> {
    pub fn add(
        &mut self,
        model: Arc<GpuModel>,
        place: Placement,
        pose: Option<&'a NodePose>,
        casts: bool,
    ) {
        let models = &mut self.models;
        let at = *self
            .known
            .entry((Arc::as_ptr(&model), casts))
            .or_insert_with(|| {
                models.push((model, Vec::new(), Vec::new(), casts));
                models.len() - 1
            });
        models[at].1.push(place);
        models[at].2.push(pose);
    }

    pub fn batches(&self) -> impl Iterator<Item = Batch<'_>> {
        self.models
            .iter()
            .map(|(model, placements, poses, casts)| Batch {
                model,
                placements,
                poses,
                casts: *casts,
            })
    }
}
