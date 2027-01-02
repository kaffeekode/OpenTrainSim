//! Reading a blueprint's parts, models, animations and textures, each once and kept.

use super::*;
use crate::points::LEVER_ANIMATION;
use crate::wires;

impl Loader {
    /// The season of the textures loaded from now on, as [`Uploader::season`] numbers them.
    pub fn set_season(&self, season: i32) {
        self.uploader.set_season(season);
    }

    pub(super) fn parts(&self, id: &BlueprintId, depth: usize) -> Parts {
        // Letter case varies between objects of the same kind.
        let key = BlueprintId {
            provider: id.provider.to_lowercase(),
            product: id.product.to_lowercase(),
            path: id.path.to_lowercase(),
        };
        self.blueprints.get(key, || {
            let parts = self.read_parts(id, depth);
            let parts = parts.inspect_err(|error| {
                eprintln!("{}/{}/{}: {error}", id.provider, id.product, id.path);
            });
            Arc::new(parts.unwrap_or_default())
        })
    }

    pub(super) fn read_parts(&self, id: &BlueprintId, depth: usize) -> Result<Vec<Part>> {
        let bytes = self
            .library
            .read_blueprint(&id.provider, &id.product, &id.path)
            .ok_or("not installed")??;
        let blueprint = ObjectBlueprint::read(&bytes)?;
        if blueprint.is_editor_only() {
            return Ok(Vec::new());
        }
        let own = blueprint
            .geometry
            .as_deref()
            .and_then(|name| self.model(name));
        let clock = match &blueprint.clock {
            Some(Clock::Analog(hands)) => Some(Face::Hands(Arc::new(
                hands.iter().map(|name| self.animation(name)).collect(),
            ))),
            Some(Clock::Digital) => blueprint
                .geometry
                .as_deref()
                .map(|name| self.digits(name, &bytes))
                .transpose()?
                .map(|digits| Face::Digits(Arc::new(digits))),
            None => None,
        };
        // Only blueprints that name texture sets for characters can show text.
        let own_text = blueprint
            .geometry
            .as_deref()
            .filter(|_| contains(&bytes, b"PrimaryNamedTextureSet"))
            .map(|name| Arc::new((name.to_owned(), bytes.clone())));
        // Until something writes on it, the game shows "0" with both sets: only the groups for one
        // digit (IDA: the scenery constructor starts with those texts and its text-changed flag set).
        let own = match (own, &own_text, &clock) {
            (Some((_, pick)), Some(source), None) => match self.text_face(source) {
                Some(face) => Some((Arc::new(self.write(&face, UNWRITTEN, UNWRITTEN)), pick)),
                None => self.model(&source.0),
            },
            (own, ..) => own,
        };
        let animation = blueprint
            .animation
            .as_deref()
            .and_then(|name| self.animation(name));
        // The last of that name, where there are two (IDA: each replaces the one before).
        let lever = blueprint
            .named_animations
            .iter()
            .rfind(|(id, _)| id == LEVER_ANIMATION)
            .and_then(|(_, name)| self.animation(name));
        let mut parts: Vec<_> = own
            .map(|(model, surfaces)| Part {
                model,
                surfaces,
                pickable: blueprint.pickable,
                casts: blueprint.casts,
                to_object: Mat4::IDENTITY,
                palettes: [blueprint.palettes[0], blueprint.palettes[1]],
                animation,
                lever,
                clock,
                text: own_text.clone(),
                slots: Arc::default(),
                mount: None,
            })
            .into_iter()
            .collect();
        // A blueprint that holds itself would wait for itself for ever.
        for (slot, child) in blueprint.made_children(id, |id| self.is_installed(id)) {
            if depth == 0 {
                break;
            }
            let to_parent = Mat4::from_cols_array(&child.matrix);
            let inner = self.parts(&child.blueprint, depth - 1);
            parts.extend(inner.iter().map(|part| Part {
                model: part.model.clone(),
                surfaces: part.surfaces.clone(),
                pickable: part.pickable,
                casts: part.casts,
                to_object: to_parent * part.to_object,
                palettes: part.palettes,
                animation: part.animation.clone(),
                lever: part.lever.clone(),
                clock: part.clock.clone(),
                text: part.text.clone(),
                slots: [slot].iter().chain(&*part.slots).copied().collect(),
                mount: Some((slot, to_parent)),
            }));
        }
        Ok(parts)
    }

    pub(super) fn is_installed(&self, id: &BlueprintId) -> bool {
        let file = (self.library).find_blueprint(&id.provider, &id.product, &id.path);
        file.is_some()
    }

    pub(super) fn model(&self, name: &str) -> Option<Solid> {
        self.models.get(name.to_lowercase(), || {
            self.read_model(name)
                .inspect_err(|error| eprintln!("model {name}: {error}"))
                .ok()
        })
    }

    pub(super) fn animation(&self, name: &str) -> Option<Arc<Animation>> {
        self.animations.get(name.to_lowercase(), || {
            match self.library.read_animation(name)? {
                Ok(animation) => Some(Arc::new(animation)),
                Err(error) => {
                    eprintln!("animation {name}: {error}");
                    None
                }
            }
        })
    }

    pub(super) fn read_model(&self, name: &str) -> Result<Solid> {
        let (path, folder) = self.library.find_model(name).ok_or("not found")?;
        let key = self.library.model_key(name);
        let mut model = assets::read_model_with_key(&assets::read_file(path)?, key.as_deref())?;
        let pick = PickMesh::new(&model);
        wires::take_from(&mut model);
        let gpu = GpuModel::new(&self.uploader, &model, |texture| {
            self.texture(folder, texture)
        });
        Ok((Arc::new(gpu), Arc::new(pick)))
    }

    /// Beside the model, or else from `Assets`, as the names in a texture set are; for the season.
    pub(super) fn find_texture(&self, folder: &str, name: &str) -> Option<PathBuf> {
        assets::find_in_season(name, self.uploader.season(), |name| {
            let beside = self.library.find_texture(folder, name);
            beside.or_else(|| self.library.find_texture("", name))
        })
    }

    pub(super) fn texture(&self, folder: &str, name: &str) -> Option<GpuTexture> {
        // The game supplies the real one.
        if name.to_lowercase().ends_with("dummy") {
            return None;
        }
        let Some(path) = self.find_texture(folder, name) else {
            eprintln!("texture {name} of {folder}: not found");
            return None;
        };
        self.textures.get(path.clone(), || {
            let read = || -> Result<_> {
                let texture = assets::read_texture(&assets::read_file(&path)?)?;
                Ok(self
                    .uploader
                    .texture(&texture)
                    .ok_or("does not fit the GPU")?)
            };
            self.uploader
                .file_texture(&path, read)
                .inspect_err(|error| eprintln!("{}: {error}", path.display()))
                .ok()
        })
    }
}
