//! Track sections and the meshes picked from them.

use super::*;

/// What junctions are built from when a track section's own junction cross-section is missing.
const FALLBACK_CAP: &str = "Kuju\\RailSimulator\\RailNetwork\\Track\\oxfo_padd_track01cap";

impl Loader {
    /// What a section blueprint draws along a ribbon. `None` if it draws nothing.
    pub fn section(&self, id: &BlueprintId) -> Option<Arc<Section>> {
        let key = BlueprintId {
            provider: id.provider.to_lowercase(),
            product: id.product.to_lowercase(),
            path: id.path.to_lowercase(),
        };
        self.sections.get(key, || {
            self.read_section(id)
                .inspect_err(|error| {
                    eprintln!(
                        "section {}/{}/{}: {error}",
                        id.provider, id.product, id.path
                    );
                })
                .ok()
                .flatten()
                .map(Arc::new)
        })
    }

    pub(super) fn read_section(&self, id: &BlueprintId) -> Result<Option<Section>> {
        let bytes = self
            .library
            .read_blueprint(&id.provider, &id.product, &id.path)
            .ok_or("not installed")??;
        let blueprint = SectionBlueprint::read(&bytes)?;
        let Some(name) = blueprint.cross_section.filter(|_| !blueprint.editor_only) else {
            return Ok(None);
        };
        let (path, folder) = self
            .library
            .find_cross_section(&name)
            .ok_or_else(|| format!("cross-section {name} not found"))?;
        let outlines = assets::read_cross_sections(&assets::read_file(path)?)?;
        let junction = blueprint.junction.and_then(|properties| {
            let (cap, (path, folder)) = self.junction_section(&name, blueprint.junction_section)?;
            let parts = assets::read_file(path)
                .map_err(|error| error.to_string())
                .and_then(|bytes| {
                    assets::read_cross_sections(&bytes).map_err(|error| error.to_string())
                })
                .inspect_err(|error| eprintln!("cross-section {cap}: {error}"))
                .ok()?;
            JunctionKit::new(properties, parts, folder)
        });
        Ok(Some(Section {
            outlines,
            folder: folder.to_owned(),
            junction,
            wire: blueprint.wire,
            standing: self.standing(blueprint.standing),
        }))
    }

    fn standing(&self, rules: StandingModels) -> Standing {
        // The original takes the model of the blueprint itself, without its children.
        let own = |id: &Option<BlueprintId>| {
            let parts = id.as_ref().map(|id| self.parts(id, Self::DEPTH));
            let parts = parts.iter().flat_map(|parts| parts.iter());
            let own = parts.filter(|part| part.mount.is_none()).cloned();
            Arc::new(own.collect())
        };
        Standing {
            start: own(&rules.start),
            middle: own(&rules.middle),
            end: own(&rules.end),
            rules,
        }
    }

    /// One of a section's models, put at `place`. `None` if the section has none there.
    pub fn stand(parts: &Parts, place: Placement) -> Option<Object> {
        (!parts.is_empty()).then(|| Object {
            parts: parts.clone(),
            place,
            palettes: None,
            id: Guid::default(),
        })
    }

    /// The cross-section a track section's junctions are built from, with its file: the
    /// blueprint's `CrossSectionCapID`, else the section's own name with `cap` after it, else
    /// the stock Paddington one when neither is installed (as the original does).
    fn junction_section(
        &self,
        section: &str,
        cap: Option<String>,
    ) -> Option<(String, (PathBuf, String))> {
        let names = [
            cap.unwrap_or_else(|| format!("{section}cap")),
            FALLBACK_CAP.to_owned(),
        ];
        names.into_iter().find_map(|name| {
            let (path, folder) = self.library.find_cross_section(&name)?;
            let folder = folder.to_owned();
            Some((name, (path, folder)))
        })
    }

    /// A model made by the viewer, standing at `position`. `folders` says where each texture is.
    pub fn mesh(
        &self,
        model: &Model,
        position: glam::DVec3,
        folders: &HashMap<String, String>,
    ) -> Option<Object> {
        let gpu = GpuModel::new(&self.uploader, model, |texture| {
            let folder = folders.get(&texture.to_lowercase())?;
            self.texture(folder, texture)
        });
        let part = Part {
            model: Arc::new(gpu.with_plain_detail()),
            surfaces: Arc::new(PickMesh::new(model)),
            // Track, road and lofts are hit whatever their blueprints say.
            pickable: true,
            casts: true,
            to_object: Mat4::IDENTITY,
            palettes: [Some(0); 2],
            animation: None,
            clock: None,
            text: None,
            slots: Arc::default(),
            lever: None,
            mount: None,
        };
        Some(Object {
            id: Guid::default(),
            palettes: None,
            parts: Arc::new(vec![part]),
            place: Placement {
                position,
                axes: Mat3::IDENTITY,
                palettes: [0; 2],
            },
        })
    }
}
