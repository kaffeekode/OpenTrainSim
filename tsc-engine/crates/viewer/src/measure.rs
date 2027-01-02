//! Drives without a window for a while and prints what that costs: GPU memory, the time of each
//! part of a frame, and a fingerprint of the trains that only changes when the simulation does.

use std::time::Instant;

use crate::args::Args;
use crate::loader::{Content, Result};
use crate::screenshot::{self, Opened};

/// Pixels of the picture that is drawn and thrown away, without `--size`.
const SIZE: (u32, u32) = (1920, 1080);
const FRAME: f64 = 1.0 / 30.0;
/// Frames between two reports.
const REPORT: usize = 300;
/// What a frame is made up of.
const PARTS: [&str; 4] = ["simulation", "loading", "drawing", "GPU"];

/// Milliseconds spent on one part of the frames since the last report.
#[derive(Clone, Copy, Default)]
struct Spent {
    total: f64,
    worst: f64,
}

impl Spent {
    fn add(&mut self, milliseconds: f64) {
        self.total += milliseconds;
        self.worst = self.worst.max(milliseconds);
    }
}

pub fn run(args: &Args, seconds: f64) -> Result<()> {
    let Opened {
        device,
        mut renderer,
        mut content,
        mut rig,
        ..
    } = screenshot::open(args)?;
    let size = if args.size_given { args.size } else { SIZE };
    let target = screenshot::target(&device, screenshot::FORMAT, size);
    let view = target.create_view(&Default::default());
    let frames = (seconds / FRAME).ceil() as usize;
    let mut spent = [Spent::default(); PARTS.len()];
    let mut since = 0;
    for frame in 0..=frames {
        let mut marks = vec![Instant::now()];
        content.advance(FRAME);
        let mut camera = content.camera(&mut rig, FRAME, Default::default());
        if let Some(drive) = content.drive_mut() {
            drive.listen(&camera, rig.inside(drive.seen_cab().vehicle));
        }
        if args.fly != 0.0 {
            // North of where the train is, and above the houses.
            camera.position.z += args.fly * frame as f64 * FRAME;
            camera.position.y += 40.0;
        }
        marks.push(Instant::now());
        // Everything is there at the start, and then comes as it would in the window.
        content.update(&mut renderer, &camera, frame == 0);
        marks.push(Instant::now());
        content.draw(&mut renderer, &view, size, &camera, frame as f64 * FRAME);
        marks.push(Instant::now());
        device.poll(wgpu::PollType::wait_indefinitely())?;
        marks.push(Instant::now());
        for (spent, pair) in spent.iter_mut().zip(marks.windows(2)) {
            spent.add((pair[1] - pair[0]).as_secs_f64() * 1000.0);
        }
        since += 1;
        if frame % REPORT == 0 || frame == frames {
            println!("after {:.0} s", frame as f64 * FRAME);
            for line in crate::gpu_report::lines(&renderer) {
                println!("  {line}");
            }
            for (part, spent) in PARTS.iter().zip(&spent) {
                let each = spent.total / f64::from(since);
                println!(
                    "  {part}: {each:.2} ms a frame, {:.1} at worst",
                    spent.worst
                );
            }
            if let Content::Route(route) = &content {
                println!("  {}", route.loaded());
                println!("  trains: {:016x}", route.fingerprint());
            }
            (spent, since) = Default::default();
        }
    }
    Ok(())
}
