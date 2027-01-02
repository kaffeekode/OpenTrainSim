//! The cab model and its parts, and text drawn on models.

use std::path::PathBuf;

use render::Uploader;

use super::*;
use crate::drive::CabChild;
use crate::loader::open_with;
use crate::popup::Popup;

/// A cab seen from inside: its model with the surfaces for the mouse to hit, and the parts added.
#[derive(Default)]
pub(super) struct Cab {
    pub model: Option<(GpuModel, PickMesh)>,
    pub parts: Vec<CabPart>,
}

impl Cab {
    /// Reads the cab gone to last in `drive`.
    pub fn of(drive: Option<&Drive>, library: &Library, uploader: &Uploader) -> Self {
        let order = drive.map(Order::of);
        order.map_or_else(Self::default, |order| order.load(library, uploader))
    }
}

/// What a cab is loaded from.
#[derive(Clone)]
struct Order {
    number: u64,
    model: Option<PathBuf>,
    vehicle: Option<PathBuf>,
}

impl Order {
    fn of(drive: &Drive) -> Self {
        Self {
            number: drive.wanted_number(),
            model: drive.cab_model().map(Path::to_owned),
            vehicle: drive.wanted_vehicle().map(Path::to_owned),
        }
    }

    fn load(&self, library: &Library, uploader: &Uploader) -> Cab {
        let model = self.model.as_deref().and_then(|path| {
            open_with(uploader, path)
                .map(|(gpu, model)| (gpu, PickMesh::new(&model)))
                .inspect_err(|error| eprintln!("{error}"))
                .ok()
        });
        let vehicle = self.vehicle.as_deref();
        let bytes = vehicle.and_then(|path| assets::read_file(path).ok());
        let parts = bytes.map(|bytes| load_cab_parts(library, &bytes, uploader));
        Cab {
            model,
            parts: parts.unwrap_or_default(),
        }
    }
}

/// Loads cabs on a thread of its own.
pub(super) struct Cabs {
    order: Arc<Mutex<Option<Order>>>,
    workers: Workers<u64, Option<Cab>>,
    /// The number of the cab that is shown, and of the one asked for last.
    shown: u64,
    asked: u64,
}

impl Cabs {
    /// The cab the train starts with, whose number is 0, is there already.
    pub fn new(library: Arc<Library>, uploader: Uploader) -> Self {
        let order = Arc::<Mutex<Option<Order>>>::default();
        let last = order.clone();
        let workers = Workers::with_threads(1, move |number| {
            let order = last.lock().unwrap_or_else(PoisonError::into_inner).clone();
            // The player has gone on to another one otherwise.
            let order = order.filter(|order| order.number == number)?;
            Some(order.load(&library, &uploader))
        });
        Self {
            order,
            workers,
            shown: 0,
            asked: 0,
        }
    }

    fn ask(&mut self, order: Order) {
        self.asked = order.number;
        // First, as the worker looks for it at once.
        *self.order.lock().unwrap_or_else(PoisonError::into_inner) = Some(order);
        self.workers.want(std::iter::once(self.asked));
    }
}

impl Train {
    /// Has the cab the player has gone to loaded, if it is another one than is shown, and shows it
    /// when it is there. Until then the old one stays. With `wait`, it is there afterwards. Returns
    /// those that are not shown any more, which take a while to let go of.
    pub(super) fn follow_cab(&mut self, wait: bool) -> Vec<Cab> {
        let mut gone = Vec::new();
        let Some(drive) = &mut self.drive else {
            return gone;
        };
        let wanted = drive.wanted_number();
        if wanted != self.cabs.shown && wanted != self.cabs.asked {
            self.cabs.ask(Order::of(drive));
        }
        loop {
            let done = if wait {
                self.cabs.workers.wait()
            } else {
                self.cabs.workers.take()
            };
            let Some((number, cab)) = done else {
                return gone;
            };
            let Some(cab) = cab else { continue };
            if number != wanted || number == self.cabs.shown {
                gone.push(cab);
                continue;
            }
            self.cabs.shown = number;
            gone.push(Cab {
                model: std::mem::replace(&mut self.cab, cab.model),
                parts: std::mem::replace(&mut self.cab_parts, cab.parts),
            });
            self.cab_pose = None;
            drive.cab_loaded();
        }
    }
}

/// The vehicle's children that are only seen from inside.
fn load_cab_parts(library: &Library, bytes: &[u8], uploader: &Uploader) -> Vec<CabPart> {
    crate::drive::cab_children(library, bytes)
        .into_iter()
        .filter_map(
            |CabChild {
                 child,
                 bytes,
                 part,
                 path: place,
             }| {
                let (path, _) = library.find_model(part.geometry.as_deref()?)?;
                let (model, source) = open_with(uploader, &path)
                    .inspect_err(|error| eprintln!("{}: {error}", child.name))
                    .ok()?;
                let clock = matches!(part.clock, Some(world::Clock::Digital)).then(|| {
                    let textures = source.materials.iter().flat_map(|of| &of.textures);
                    let mut names = textures.map(|name| name.to_ascii_lowercase());
                    names.any(|name| name.contains("secondarynumber_"))
                });
                let mesh = (place.len() == 1).then(|| PickMesh::new(&source));
                let blank = Lettered::new(model, source);
                let set = |field| named_texture_set(library, &bytes, field).unwrap_or_default();
                let (primary, secondary) = (
                    set("PrimaryNamedTextureSet"),
                    set("SecondaryNamedTextureSet"),
                );
                crate::garage::learn(uploader, &path, &blank, [&primary, &secondary]);
                Some(CabPart {
                    name: child.name,
                    child: place,
                    matrix: Mat4::from_cols_array(&child.matrix),
                    path,
                    primary,
                    secondary,
                    clock,
                    texts: [None, None],
                    pose: blank.model().nodes().rest_pose(),
                    mesh,
                    model: blank.model().clone(),
                    blank,
                })
            },
        )
        .collect()
}

/// Reads the digit-to-texture map from a blueprint's named texture set, and the vehicle's children
/// that have models; those only seen from inside too if `with_internal`.
pub(super) fn text_geometry(
    library: &Library,
    blueprint_bytes: &[u8],
    with_internal: bool,
) -> (HashMap<String, String>, Vec<TextModel>) {
    let object = world::ObjectBlueprint::read(blueprint_bytes).ok();
    let root_digits =
        named_texture_set(library, blueprint_bytes, "PrimaryNamedTextureSet").unwrap_or_default();
    let text_models = object
        .into_iter()
        .flat_map(|blueprint| {
            let animated = blueprint.animated_model;
            let children = blueprint.children.into_iter().enumerate();
            children.map(move |(index, child)| (index, child, animated))
        })
        .filter_map(|(index, child, on_animated)| {
            let child_bytes = library
                .read_blueprint(
                    &child.blueprint.provider,
                    &child.blueprint.product,
                    &child.blueprint.path,
                )?
                .ok()?;
            let child_blueprint = world::ObjectBlueprint::read(&child_bytes).ok()?;
            let geometry = child_blueprint.geometry.as_deref()?;
            let is_text = child.name.to_ascii_lowercase().contains("number")
                || geometry.to_ascii_lowercase().contains("number");
            // Any other child is drawn as it is, with nodes scripts move.
            let internal = !is_text && child_blueprint.internal_view;
            if !is_text && child_blueprint.is_editor_only() || internal && !with_internal {
                return None;
            }
            let digits = if is_text {
                named_texture_set(library, &child_bytes, "PrimaryNamedTextureSet")?
            } else {
                HashMap::new()
            };
            let (path, _) = library.find_model(geometry)?;
            Some(TextModel {
                name: child.name,
                index,
                matrix: Mat4::from_cols_array(&child.matrix),
                parent_node: child.parent_node,
                on_animated,
                path,
                digits,
                text: None,
                palettes: [child_blueprint.palettes[0], child_blueprint.palettes[1]],
                model: None,
                lettered: None,
                plain: !is_text,
                internal,
                all_views: child_blueprint.all_views,
                casts: child_blueprint.casts,
                pose: None,
            })
        })
        .collect();
    (root_digits, text_models)
}

impl RouteView {
    /// Tells the player why the cab they asked for is not shown.
    pub(super) fn say_no_cab(&mut self) {
        /// Seconds it stays.
        const SHOWN: f64 = 6.0;
        if self.train.as_ref().is_none_or(|own| own.drive.is_none()) {
            return;
        }
        self.popups.push(Popup {
            title: "No cab".to_owned(),
            paragraphs: vec!["The vehicle you are driving has no cab to look from.".to_owned()],
            left: Some(SHOWN),
            alert: true,
            ..Popup::default()
        });
    }
}
