//! Exclusive access groups for a fixed simulation horizon. Each node lists
//! the physical resources it can touch, including reads of free capacity.
//! Equal resource IDs mean shared state. Constant signals need no ID.

use std::collections::BTreeMap;
#[cfg(test)]
mod tests;

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Return components in first-member order, with the original arbitration
/// order preserved within each component. An isolated node is its own group.
/// Unknown endpoints must be resolved or rejected by the caller.
pub fn components<R: Ord>(
    nodes: impl IntoIterator<Item = impl IntoIterator<Item = R>>,
) -> Vec<Vec<usize>> {
    let mut users = BTreeMap::new();
    let mut parent = Vec::new();
    let mut size = Vec::new();
    for (i, resources) in nodes.into_iter().enumerate() {
        parent.push(i);
        size.push(1usize);
        for id in resources {
            let first = *users.entry(id).or_insert(i);
            let mut a = root(&mut parent, first);
            let mut b = root(&mut parent, i);
            if a == b {
                continue;
            }
            if size[a] < size[b] {
                std::mem::swap(&mut a, &mut b);
            }
            parent[b] = a;
            size[a] += size[b];
        }
    }
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut group = vec![None; parent.len()];
    for i in 0..parent.len() {
        let r = root(&mut parent, i);
        let k = *group[r].get_or_insert_with(|| {
            out.push(vec![]);
            out.len() - 1
        });
        out[k].push(i);
    }
    out
}

use super::Operation;

impl Operation {
    pub(super) fn resources(&self) -> impl Iterator<Item = usize> + '_ {
        self.inputs.iter().map(|x| x.0).chain([self.output.0])
    }
}

/// Index lists only. The original plant remains the sole owner of the stocks.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Group {
    pub ops: Vec<usize>,
    pub bins: Vec<usize>,
    pub internal: Vec<usize>,
}

pub(super) fn compile(ops: &[Operation], buffers: usize) -> Vec<Group> {
    let mut groups = components(ops.iter().map(Operation::resources))
        .into_iter()
        .map(|ops| Group {
            ops,
            bins: vec![],
            internal: vec![],
        })
        .collect::<Vec<_>>();
    let mut owners = vec![None; buffers];
    let mut read = vec![false; buffers];
    let mut written = vec![false; buffers];
    for (group, g) in groups.iter().enumerate() {
        for &i in &g.ops {
            let op = &ops[i];
            for &(b, _) in &op.inputs {
                read[b] = true;
                owners[b] = Some(group);
            }
            written[op.output.0] = true;
            owners[op.output.0] = Some(group);
        }
    }
    for (b, owner) in owners.into_iter().enumerate() {
        if let Some(k) = owner {
            groups[k].bins.push(b);
            if read[b] && written[b] {
                groups[k].internal.push(b);
            }
        }
    }
    groups
}
