//! Planning a frame: which batches draw with which matrices, and the bind groups and buffers it needs.

use std::ops::Range;

use super::still::Standing;
use super::*;

/// What to draw and in which order, and the lists that are used to find it. It is kept from frame to
/// frame, so that their memory is only asked for once.
#[derive(Default)]
pub(super) struct Plan<'a> {
    pub calls: Vec<Call<'a>>,
    /// How many of the calls are for solid surfaces, which come first.
    pub solid: usize,
    /// How many are for those and what lies on the ground.
    pub over_ground: usize,
    /// Where the glass begins that shows what is behind it.
    pub glass: usize,
    pub instances: Vec<Instance>,
    /// The matrices of the bones of what is skinned: see [`Instance::extra`].
    pub bones: Vec<Mat4>,
    /// See `lamp_list` in `frame.wgsl`.
    pub lamp_list: Vec<u32>,
    standing: Standing<'a>,
    /// The copies that can be seen, those of a model together.
    copies: Vec<Copy<'a>>,
    /// The models that can be seen, and where their copies are.
    near: Vec<(&'a GpuModel, Range<usize>)>,
    turns: Turns<'a>,
    sorted: Vec<Sorted<'a>>,
    /// As `sorted`, for the panes of wet glass, which come last.
    panes: Vec<Sorted<'a>>,
    order: Order,
}

/// A copy of a model: how near it comes to the camera, where it is, its nodes and its palettes.
type Copy<'a> = (f32, Mat4, Option<&'a NodePose>, [u8; 2]);

/// A draw of one copy that is put in order by its distance, which comes first. The last is the
/// number of its instance.
type Sorted<'a> = (f32, &'a GpuModel, &'a GpuDraw, PipelineKey, u32);

/// The calls that share their copies, by when it is their turn.
#[derive(Default)]
pub(super) struct Turns<'a> {
    lit: Vec<Call<'a>>,
    /// These leave a mark for the decals. They come after the lit ones, which then have none to
    /// take away, as marking every pixel costs a lot.
    unlit: Vec<Call<'a>>,
    decals: Vec<Call<'a>>,
    /// What is not solid in groves. It is not put in order with anything else, as one call has all
    /// of its copies.
    pub planted: Vec<Call<'a>>,
    wires: Vec<Call<'a>>,
}

impl<'a> Turns<'a> {
    /// The calls that one for `draw` belongs with. `None` if its copies have to be sorted.
    pub fn of(&mut self, draw: &GpuDraw) -> Option<&mut Vec<Call<'a>>> {
        match draw.stage {
            Stage::Solid if draw.key.mark == Mark::SetUnlit => Some(&mut self.unlit),
            Stage::Solid => Some(&mut self.lit),
            Stage::Decal => Some(&mut self.decals),
            Stage::Wire => Some(&mut self.wires),
            Stage::Sorted | Stage::Glass | Stage::ShadowOnly => None,
        }
    }

    fn emptied<'b>(self) -> Turns<'b> {
        Turns {
            lit: emptied(self.lit),
            unlit: emptied(self.unlit),
            decals: emptied(self.decals),
            planted: emptied(self.planted),
            wires: emptied(self.wires),
        }
    }
}

/// The order to draw solid surfaces in. What is near still hides most of what is behind it, but as
/// little as possible has to be set between two draws.
#[derive(Default)]
struct Order {
    /// Those of each distance band, as they come.
    pipelines: Vec<(u8, PipelineKey)>,
    /// What the draws are sorted by, which ends with their number.
    turns: Vec<(Turn, usize)>,
}

/// A distance band, and numbers for the pipeline, the model and the material.
type Turn = (u8, usize, usize, usize);

impl Order {
    /// Puts draws in order, each given by how near it comes, its pipeline, something that only its
    /// model has, and its material. Within a band the pipeline of the first comes first, so the
    /// nearest should be at the front.
    fn find(&mut self, draws: impl Iterator<Item = (f32, PipelineKey, usize, usize)>) {
        self.pipelines.clear();
        self.turns.clear();
        let (mut models, mut last) = (0, None);
        for (at, (away, key, model, material)) in draws.enumerate() {
            if last.replace(model) != Some(model) {
                models += 1;
            }
            let pipeline = (band(away), key);
            let known = self.pipelines.iter().position(|known| *known == pipeline);
            let number = known.unwrap_or_else(|| {
                self.pipelines.push(pipeline);
                self.pipelines.len() - 1
            });
            self.turns
                .push(((pipeline.0, number, models, material), at));
        }
        self.turns.sort_unstable();
    }
}

/// How far away something is, coarsely.
fn band(away: f32) -> u8 {
    /// Where each band but the first begins, in metres.
    const STARTS: [f32; 3] = [32.0, 128.0, 512.0];
    STARTS.iter().filter(|&&start| away >= start).count() as u8
}

/// The memory of a list, for one of things that may live for another time.
pub fn emptied<T, U>(mut list: Vec<T>) -> Vec<U> {
    list.clear();
    // Collecting takes over the memory if both are as large.
    list.into_iter().map(|_| unreachable!()).collect()
}

/// From how many placements on they are placed by several threads.
const SHARED_FROM: usize = 40_000;

/// The copies of a batch that can be seen, of some of them.
fn seen<'a>(view: &View, batch: &Batch<'a>, among: Range<usize>) -> impl Iterator<Item = Copy<'a>> {
    let copies = batch.placements[among.clone()].iter().zip(among);
    copies.filter_map(|(placement, index)| {
        let pose = batch.poses.get(index).copied().flatten();
        let (distance, place) = batch.model.place(placement, view)?;
        Some((distance, place, pose, placement.palettes))
    })
}

/// Places all those in `among` with several threads. Returns them in pieces, each with the number
/// of its batch, in the same order.
fn places_shared<'a>(
    view: &View,
    batches: &[Batch<'a>],
    among: &[(usize, Range<usize>)],
    total: usize,
) -> Vec<(usize, Vec<Copy<'a>>)> {
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().min(8));
    // Pieces of at most this many, each thread taking every `threads`th, so that they have
    // about as much to do.
    let size = total.div_ceil(threads * 8);
    let pieces: Vec<(usize, Range<usize>)> = among
        .iter()
        .flat_map(|(number, copies)| {
            let end = copies.end;
            (copies.start..end)
                .step_by(size)
                .map(move |from| (*number, from..end.min(from + size)))
        })
        .collect();
    let mut placed: Vec<_> = pieces.iter().map(|(at, _)| (*at, Vec::new())).collect();
    std::thread::scope(|scope| {
        let pieces = &pieces;
        let workers: Vec<_> = (0..threads)
            .map(|first| {
                scope.spawn(move || {
                    let mine = pieces.iter().enumerate().skip(first).step_by(threads);
                    mine.map(|(at, (number, among))| {
                        (at, seen(view, &batches[*number], among.clone()).collect())
                    })
                    .collect::<Vec<_>>()
                })
            })
            .collect();
        for worker in workers {
            match worker.join() {
                Ok(found) => found
                    .into_iter()
                    .for_each(|(at, copies)| placed[at].1 = copies),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    });
    placed
}

impl<'a> Plan<'a> {
    /// An empty one with the memory of this one.
    pub fn emptied<'b>(self) -> Plan<'b> {
        Plan {
            calls: emptied(self.calls),
            solid: 0,
            over_ground: 0,
            glass: 0,
            instances: emptied(self.instances),
            bones: emptied(self.bones),
            lamp_list: emptied(self.lamp_list),
            standing: self.standing.emptied(),
            copies: emptied(self.copies),
            near: emptied(self.near),
            turns: self.turns.emptied(),
            sorted: emptied(self.sorted),
            panes: emptied(self.panes),
            order: self.order,
        }
    }

    /// Finds the copies that can be seen, of those that do not stand on the GPU. Many of them are
    /// looked at side by side.
    fn find_copies(&mut self, view: &View, batches: &[Batch<'a>]) {
        let (copies, near) = (&mut self.copies, &mut self.near);
        let mut last = None;
        // Those of a batch follow each other.
        let mut add = |number: usize, found: &mut dyn Iterator<Item = Copy<'a>>| {
            let start = copies.len();
            copies.extend(found);
            let end = copies.len();
            if start == end {
                return;
            }
            match near.last_mut() {
                Some((_, known)) if last == Some(number) => known.end = end,
                _ => near.push((batches[number].model, start..end)),
            }
            last = Some(number);
        };
        let among = &self.standing.apart;
        let total = among.iter().map(|(_, copies)| copies.len()).sum();
        if total < SHARED_FROM {
            for (number, copies) in among {
                add(*number, &mut seen(view, &batches[*number], copies.clone()));
            }
        } else {
            for (number, copies) in places_shared(view, batches, among, total) {
                add(number, &mut copies.into_iter());
            }
        }
    }
}

/// Decides what to draw. `lamps` are the ones that are lit, and `plan` is empty.
pub(super) fn plan<'a>(
    mut plan: Plan<'a>,
    view: &View,
    batches: &[Batch<'a>],
    (stills, groves): (Option<&'a Stills>, &[&'a Grove]),
    night: bool,
    lamps: &[GpuLamp],
) -> Plan<'a> {
    clusters::lamp_list(view, lamps, &mut plan.lamp_list);
    let is_faded = |copy: &Copy| copy.2.is_some_and(|pose| pose.opacity() < 1.0);
    plan.standing.find(view, batches, stills, night);
    plan.find_copies(view, batches);
    let Plan {
        calls,
        solid,
        over_ground,
        glass,
        instances,
        bones,
        standing,
        copies,
        near,
        turns,
        sorted,
        panes,
        order,
        ..
    } = &mut plan;
    // What is near hides what is behind it, so that is not worked out in vain.
    for (_, of) in near.iter() {
        copies[of.clone()].sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    near.sort_by(|a, b| copies[a.1.start].0.total_cmp(&copies[b.1.start].0));
    // A draw in one copy, if it shows.
    let mut instance = |model: &GpuModel, draw: &GpuDraw, (_, place, pose, palettes): &Copy| {
        if !model.shows(draw, place, view, *pose, night) {
            return None;
        }
        let matrix = place * model.nodes().node_matrix(draw.node, *pose);
        let first_bone = bones.len();
        let (centre, radius) = if draw.bones.is_empty() {
            draw.sphere(&matrix)
        } else {
            pose_bones(&draw.bones, model.nodes(), *pose, place, bones)
        };
        if !view.sees(centre, radius) {
            bones.truncate(first_bone);
            return None;
        }
        let lamplit = lamps.iter().any(|lamp| lamp.reaches(centre, radius));
        let gone = 1.0 - pose.map_or(1.0, NodePose::opacity);
        Some(Instance::new(
            &matrix,
            lamplit,
            gone,
            first_bone as u32,
            *palettes,
        ))
    };

    for (model, of) in near.iter() {
        let copies = &copies[of.clone()];
        let fading = copies.iter().any(is_faded);
        let seen = |draw: &&GpuDraw| draw.stage != Stage::ShadowOnly;
        for draw in model.draws.iter().filter(seen) {
            // Copies of a model share a draw call, except where they have to be sorted.
            let shared = turns.of(draw);
            let all_sorted = shared.is_none();
            if let Some(calls) = shared {
                let first = instances.len() as u32;
                let whole = copies.iter().filter(|copy| !fading || !is_faded(copy));
                instances.extend(whole.filter_map(|copy| instance(model, draw, copy)));
                let drawn = first..instances.len() as u32;
                if !drawn.is_empty() {
                    calls.push(Call {
                        model,
                        draw,
                        key: draw.key,
                        instances: drawn,
                        still: None,
                        away: copies[0].0,
                    });
                }
            }
            if !all_sorted && !fading {
                continue;
            }
            // What is partly faded shows what is behind it, so it is sorted whatever it is.
            for copy in copies.iter().filter(|copy| all_sorted || is_faded(copy)) {
                if let Some(instance) = instance(model, draw, copy) {
                    let key = PipelineKey {
                        faded: is_faded(copy),
                        ..draw.key
                    };
                    let away = model.sort_distance(draw, &copy.1);
                    let list = if draw.stage == Stage::Glass {
                        &mut *panes
                    } else {
                        &mut *sorted
                    };
                    list.push((away, model, draw, key, instances.len() as u32));
                    instances.push(instance);
                }
            }
        }
    }
    standing.add_calls(turns);
    grove::add_calls(groves, view, night, turns);

    for found in [&mut turns.lit, &mut turns.unlit] {
        order.find(found.iter().map(|call| {
            let model = std::ptr::from_ref(call.model).addr();
            (call.away, call.key, model, call.draw.material)
        }));
        calls.extend(order.turns.iter().map(|&(_, at)| found[at].clone()));
        found.clear();
    }
    *solid = calls.len();
    calls.append(&mut turns.decals);
    *over_ground = calls.len();
    calls.append(&mut turns.planted);
    // Stable, so that draws at the same distance keep the model's order.
    sorted.sort_by(|a, b| b.0.total_cmp(&a.0));
    panes.sort_by(|a, b| b.0.total_cmp(&a.0));
    // Wires leave no depth, so what does, like a fence, has to come before them or it would cover
    // the wires in front of it. Glass nearer than that goes over them.
    let writes = |entry: &Sorted| entry.3.depth_write;
    let before_wires = sorted.iter().rposition(writes).map_or(0, |last| last + 1);
    let call = |(away, model, draw, key, index): Sorted<'a>| Call {
        model,
        draw,
        key,
        instances: index..index + 1,
        still: None,
        away,
    };
    for (number, entry) in sorted.drain(..).enumerate() {
        if number == before_wires {
            calls.append(&mut turns.wires);
        }
        calls.push(call(entry));
    }
    calls.append(&mut turns.wires);
    *glass = calls.len();
    calls.extend(panes.drain(..).map(call));
    plan
}

pub(super) fn frame_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
    [reflection, cloud_shadow]: [&wgpu::TextureView; 2],
    [lamp_list, bones]: [&wgpu::Buffer; 2],
    (shadow_maps, shadow_sampler): (&wgpu::TextureView, &wgpu::Sampler),
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("frame"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(reflection),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: lamp_list.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: bones.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(cloud_shadow),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(shadow_maps),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::Sampler(shadow_sampler),
            },
        ],
    })
}

pub(super) fn pad([x, y, z]: [f32; 3]) -> [f32; 4] {
    [x, y, z, 0.0]
}

pub(super) fn lamp_list_buffer(device: &wgpu::Device, numbers: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("lamp list"),
        size: (numbers * size_of::<u32>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(super) fn bone_buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("bones"),
        size: (count * size_of::<Mat4>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(super) fn instance_buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instances"),
        size: (count * size_of::<Instance>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_draws_go_by_band_then_pipeline_then_model_and_material() {
        let glossy = PipelineKey {
            look: Look::Glossy,
            shape: Shape::Mesh,
            blend: AlphaBlend::None,
            depth_write: true,
            two_sided: false,
            cut_out: false,
            mark: Mark::Ignore,
            pass: 0,
            forward: false,
            faded: false,
        };
        let lit = PipelineKey {
            look: Look::Lit,
            ..glossy
        };
        let draws = [
            (-2.0, lit, 70, 1),
            (-2.0, glossy, 70, 0),
            (-2.0, lit, 70, 0),
            (40.0, glossy, 50, 0),
            (50.0, lit, 60, 0),
            (60.0, glossy, 40, 0),
            // Those that stand on the GPU come last, however near they are.
            (5.0, glossy, 90, 0),
        ];
        let mut order = Order::default();
        // The second time it is used, the first leaves nothing behind.
        for _ in 0..2 {
            order.find(draws.into_iter());
            let found: Vec<_> = order.turns.iter().map(|&(_, at)| at).collect();
            assert_eq!(found, [2, 0, 1, 6, 3, 5, 4]);
        }
    }

    #[test]
    fn an_emptied_list_keeps_its_memory() {
        let text = String::from("gone after this frame");
        let mut list: Vec<(&str, usize)> = Vec::with_capacity(100);
        list.push((&text, 1));
        let memory = list.as_ptr().addr();
        let list: Vec<(&'static str, usize)> = emptied(list);
        drop(text);
        assert!(list.is_empty());
        assert_eq!((list.capacity(), list.as_ptr().addr()), (100, memory));
    }
}
