//! Permission to pass a signal at danger (spec: `signalling.md`, "Request to pass at danger").

use world::{End, Guid, TrackFollower, TrackGraph};

use lua::Lua;

use crate::links::{LinkId, Place};
use crate::{Data, Shared, Signalling, calls};

/// The track from a signal to the next one, or as far as it goes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Beyond {
    /// The stretches of ribbon, in the order they are met: from and to, the lower first.
    pub spans: Vec<(Guid, f32, f32)>,
    /// It ends at points set for another way.
    pub points_against: bool,
}

/// What came of asking to pass the next signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// The signal is not at stop: there is nothing to ask.
    NotNeeded,
    Denied,
    /// The signal has been told (message 4).
    Approved,
}

/// Permission to pass one signal at danger.
pub(crate) struct Approval {
    signal: usize,
    /// Seconds it still holds.
    pub(crate) left: f64,
}

/// Seconds a permission holds.
const HOLDS: f64 = 120.0;

/// Whether the driver has permission for what `signal` tells the player's train: having passed it
/// at danger (14), or that its TPWS brakes (12) because of the next signal. Passing any signal at
/// danger uses the permission up.
pub(crate) fn is_excused(lua: &mut Lua, shared: &Shared, signal: usize, message: i32) -> bool {
    let approved = {
        let data = shared.data.borrow();
        data.approval.as_ref().map(|approval| approval.signal)
    };
    let Some(approved) = approved else {
        return false;
    };
    match message {
        12 => {
            let from = LinkId { signal, link: 0 };
            let next = calls::next_with_answer(lua, shared, from, (true, true), "GetSignalState");
            next.is_some_and(|(next, _)| next == approved)
        }
        14 => {
            shared.data.borrow_mut().approval = None;
            signal == approved
        }
        _ => false,
    }
}

/// The most ribbons looked at, so that a loop of track ends.
const MOST_RIBBONS: usize = 20_000;

impl Signalling {
    /// The driver asks to pass the next signal ahead of `from` at danger. `may` answers for the
    /// trains on the track beyond it. `None` if there is no signal within `reach` metres. Any
    /// earlier permission is gone.
    pub fn request_pass(
        &mut self,
        from: TrackFollower,
        reach: f32,
        may: impl FnOnce(&Beyond) -> bool,
    ) -> Option<Permission> {
        self.shared.data.borrow_mut().approval = None;
        let (signal, state) = self.next_head(from, reach)?;
        if state != 2 {
            return Some(Permission::NotNeeded);
        }
        let beyond = self.shared.data.borrow().beyond(signal);
        if !beyond.is_some_and(|beyond| may(&beyond)) {
            return Some(Permission::Denied);
        }
        self.shared.data.borrow_mut().approval = Some(Approval {
            signal,
            left: HOLDS,
        });
        let head = LinkId { signal, link: 0 };
        calls::deliver(&mut self.lua, &self.shared, head, 4, b"", 1);
        Some(Permission::Approved)
    }

    /// Whether a permission has just run out with its signal still ahead of `from` and at stop.
    pub fn permission_expired(&mut self, from: TrackFollower, reach: f32) -> bool {
        let mut data = self.shared.data.borrow_mut();
        let Some(approval) = data.approval.take_if(|approval| approval.left < 0.0) else {
            return false;
        };
        drop(data);
        self.next_head(from, reach) == Some((approval.signal, 2))
    }

    /// Whether the next signal ahead of `from` is at stop; `None` if there is none within `reach` metres.
    pub fn is_at_danger(&mut self, from: TrackFollower, reach: f32) -> Option<bool> {
        self.next_head(from, reach).map(|(_, state)| state == 2)
    }

    /// The next signal ahead of `from` for its way, and its state.
    fn next_head(&mut self, from: TrackFollower, reach: f32) -> Option<(usize, i32)> {
        let heads: Vec<usize> = {
            let data = self.shared.data.borrow();
            let mut walk = data.links.walk(from, reach).heeding_points();
            std::iter::from_fn(|| walk.next(&data.links, &data.graph))
                .filter(|found| found.same_way && found.id.link == 0)
                .map(|found| found.id.signal)
                .collect()
        };
        // Signals with nothing to say, such as AWS ramps, are passed over.
        heads
            .into_iter()
            .find_map(|signal| Some((signal, self.script_state(signal)?)))
    }
}

impl Data {
    /// The track a signal guards, up to the next one that stops trains going the same way.
    /// `None` if it is not on the track.
    fn beyond(&self, signal: usize) -> Option<Beyond> {
        let head = LinkId { signal, link: 0 };
        let place = self.signals.get(signal)?.setup.links.first()?.place?;
        let end = self.next_stop(head, place);
        Some(track_between(&self.graph, place, end))
    }

    /// Where the next signal that stops trains is.
    fn next_stop(&self, head: LinkId, place: Place) -> Option<Place> {
        let mut walk = self.links.walk_from(head, place, true)?;
        let stop = std::iter::from_fn(|| walk.next(&self.links, &self.graph)).find(|found| {
            found.same_way && found.id.link == 0 && self.signals[found.id.signal].setup.stopping
        })?;
        self.signals[stop.id.signal].setup.links.first()?.place
    }
}

/// The track from one place on, the way it faces, to another or as far as it goes.
fn track_between(graph: &TrackGraph, from: Place, to: Option<Place>) -> Beyond {
    let mut beyond = Beyond::default();
    let (mut ribbon, mut forward, mut at) = (from.ribbon, from.forward, from.at);
    for _ in 0..MOST_RIBBONS {
        let end = if forward {
            graph.length(ribbon).unwrap_or(at)
        } else {
            0.0
        };
        let last = to.filter(|to| {
            let ahead = if forward { to.at >= at } else { to.at <= at };
            to.ribbon == ribbon && to.forward == forward && ahead
        });
        let until = last.map_or(end, |to| to.at);
        beyond.spans.push((ribbon, at.min(until), at.max(until)));
        if last.is_some() {
            break;
        }
        let leaving = (ribbon, if forward { End::Finish } else { End::Start });
        let Some(entered) = graph.next(leaving.0, leaving.1) else {
            break;
        };
        if graph.exit(entered).is_some_and(|exit| exit != leaving) {
            beyond.points_against = true;
            break;
        }
        ribbon = entered.0;
        forward = entered.1 == End::Start;
        at = if forward {
            0.0
        } else {
            graph.length(ribbon).unwrap_or(0.0)
        };
        if (ribbon, forward) == (from.ribbon, from.forward) {
            break;
        }
    }
    beyond
}

#[cfg(test)]
mod tests {
    use super::*;
    use world::{Connection, Junction, Network, Node, Ribbon};

    /// Ribbon 1 (100 m) leads on to 2 or, with the points thrown, to 3.
    fn turnout() -> TrackGraph {
        let ribbon = |id| Ribbon {
            id: Guid([id, 0]),
            length: 100.0,
            heights: Vec::new(),
            properties: Vec::new(),
            curves: Vec::new(),
            superelevated: false,
            one_way: None,
            edits: 0,
        };
        let connection = |id, end| Connection {
            ribbon: Guid([id, 0]),
            end,
        };
        TrackGraph::new(&Network {
            ribbons: vec![ribbon(1), ribbon(2), ribbon(3)],
            nodes: vec![Node {
                connections: vec![
                    connection(1, End::Finish),
                    connection(2, End::Start),
                    connection(3, End::Start),
                ],
                junction: Some((0, 0)),
            }],
            junctions: vec![Junction {
                kind: "cTurnoutPattern".into(),
                state: "straightState".into(),
                manual: false,
                transition_time: 0.0,
                entities: Vec::new(),
            }],
        })
    }

    fn place(ribbon: u64, at: f32, forward: bool) -> Place {
        Place {
            ribbon: Guid([ribbon, 0]),
            at,
            forward,
        }
    }

    #[test]
    fn the_track_beyond_follows_the_points_and_ends_where_they_are_against_it() {
        let mut graph = turnout();
        let id = |id| Guid([id, 0]);
        let from = place(1, 40.0, true);
        let beyond = track_between(&graph, from, None);
        assert_eq!(beyond.spans, [(id(1), 40.0, 100.0), (id(2), 0.0, 100.0)]);
        assert!(!beyond.points_against);
        let beyond = track_between(&graph, from, Some(place(2, 30.0, true)));
        assert_eq!(beyond.spans, [(id(1), 40.0, 100.0), (id(2), 0.0, 30.0)]);

        graph.set_state(0, 1);
        let beyond = track_between(&graph, from, None);
        assert_eq!(beyond.spans[1].0, id(3));
        let beyond = track_between(&graph, place(2, 60.0, false), None);
        assert_eq!(beyond.spans, [(id(2), 0.0, 60.0)]);
        assert!(beyond.points_against);
    }
}
