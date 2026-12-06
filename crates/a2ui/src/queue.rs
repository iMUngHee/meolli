//! The per-surface change queue (`docs/discord/renderer.md`, "Stale interactions"): every
//! change to one surface, from the agent or from people, waits here so each surface takes
//! its changes in one order.

use std::collections::{BTreeMap, VecDeque};

/// Where a change comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    /// A person's interaction. Taken first, because an interaction must be answered within
    /// three seconds.
    Person,
    /// An agent message.
    Agent,
}

/// Pending changes, one queue per surface with a lane for people and one for the agent.
///
/// Within a lane changes keep their order; across lanes a surface's people come first.
/// Surfaces are independent. What a change holds, and serializing each surface's changes
/// until they complete, is up to the consumer.
#[derive(Debug, Clone)]
pub struct ChangeQueue<T> {
    surfaces: BTreeMap<String, Lanes<T>>,
}

#[derive(Debug, Clone)]
struct Lanes<T> {
    person: VecDeque<T>,
    agent: VecDeque<T>,
}

impl<T> Default for ChangeQueue<T> {
    fn default() -> Self {
        Self {
            surfaces: BTreeMap::new(),
        }
    }
}

impl<T> ChangeQueue<T> {
    /// An empty queue.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues `change` for `surface_id` in `lane`.
    pub fn push(&mut self, surface_id: &str, lane: Lane, change: T) {
        let lanes = self
            .surfaces
            .entry(surface_id.to_owned())
            .or_insert_with(|| Lanes {
                person: VecDeque::new(),
                agent: VecDeque::new(),
            });
        match lane {
            Lane::Person => lanes.person.push_back(change),
            Lane::Agent => lanes.agent.push_back(change),
        }
    }

    /// The next change for `surface_id`: the oldest person change, else the oldest agent
    /// change.
    pub fn pop(&mut self, surface_id: &str) -> Option<T> {
        let lanes = self.surfaces.get_mut(surface_id)?;
        let change = lanes.person.pop_front().or_else(|| lanes.agent.pop_front());
        if lanes.person.is_empty() && lanes.agent.is_empty() {
            self.surfaces.remove(surface_id);
        }
        change
    }

    /// The surfaces with changes waiting.
    pub fn pending(&self) -> impl Iterator<Item = &str> {
        self.surfaces.keys().map(String::as_str)
    }

    /// How many changes wait for `surface_id`.
    #[must_use]
    pub fn len(&self, surface_id: &str) -> usize {
        self.surfaces
            .get(surface_id)
            .map_or(0, |l| l.person.len() + l.agent.len())
    }

    /// Whether no change waits for any surface.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.surfaces.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_lane_keeps_order_and_people_go_first() {
        let mut q = ChangeQueue::new();
        q.push("s", Lane::Agent, "a1");
        q.push("s", Lane::Agent, "a2");
        q.push("s", Lane::Agent, "a3");
        q.push("s", Lane::Person, "p1");
        q.push("s", Lane::Person, "p2");
        assert!(!q.is_empty());
        assert_eq!(q.len("s"), 5);
        let order: Vec<_> = std::iter::from_fn(|| q.pop("s")).collect();
        assert_eq!(order, ["p1", "p2", "a1", "a2", "a3"]);
        assert!(q.is_empty());
        assert_eq!(q.pop("s"), None);
    }

    #[test]
    fn surfaces_are_independent() {
        let mut q = ChangeQueue::new();
        q.push("a", Lane::Agent, 1);
        q.push("b", Lane::Person, 2);
        q.push("a", Lane::Person, 3);
        assert_eq!(q.pending().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(q.pop("b"), Some(2));
        assert_eq!(q.pending().collect::<Vec<_>>(), ["a"]);
        assert_eq!(q.pop("a"), Some(3));
        assert_eq!(q.pop("a"), Some(1));
        assert_eq!(q.len("a"), 0);
        assert!(q.is_empty());
    }
}
