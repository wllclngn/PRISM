//! The one topological sort: What a suite's steps run in, and what the line
//! for the box goes in. It counts down what each node still waits on. A node
//! that waits on nothing is ready, and the first of the ready goes next, so
//! the same graph gives the same order every time.

use std::collections::BTreeSet;

/// `after`, what each of a graph's nodes waits on, sorted: Every node that
/// can go, each after what it waits on, the first of those ready next. Then
/// the loops among those that cannot, each of its nodes after the next and
/// the last after the first.
pub fn sorted(after: &[Vec<usize>]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut waits: Vec<usize> = after.iter().map(Vec::len).collect();
    let mut named_by: Vec<Vec<usize>> = vec![Vec::new(); after.len()];
    for (at, leans) in after.iter().enumerate() {
        for lean in leans {
            named_by[*lean].push(at);
        }
    }
    let mut ready: BTreeSet<usize> = (0..after.len()).filter(|at| waits[*at] == 0).collect();
    let mut order = Vec::with_capacity(after.len());
    while let Some(at) = ready.pop_first() {
        order.push(at);
        for waiter in &named_by[at] {
            waits[*waiter] -= 1;
            if waits[*waiter] == 0 {
                ready.insert(*waiter);
            }
        }
    }
    (order, loops(after, &waits))
}

/// The loops of the nodes that still wait: Each such node waits on another
/// that does, so a walk from one to the next comes back to a node it has
/// passed, or to one that an earlier walk did.
fn loops(after: &[Vec<usize>], waits: &[usize]) -> Vec<Vec<usize>> {
    let (mut seen, mut found) = (vec![false; after.len()], Vec::new());
    for start in (0..after.len()).filter(|at| waits[*at] > 0) {
        let (mut walk, mut at) = (Vec::new(), start);
        while !seen[at] {
            seen[at] = true;
            walk.push(at);
            at = after[at].iter().copied().find(|lean| waits[*lean] > 0).unwrap_or(at);
        }
        if let Some(from) = walk.iter().position(|passed| *passed == at) {
            found.push(walk[from..].to_vec());
        }
    }
    found
}
