use std::collections::VecDeque;

use petgraph::algo::dominators::Dominators;

use crate::{il::ILBlockIdentifier, ssaify::ControlFlowGraph};

/// This iterator allows for visiting the nodes in the domtree bottom-up It guarantees for
/// all nodes `n` in the DomTree, that all of the nodes that `n` dominates are visited
/// before `n` itself is, aka postorder traversal.
pub struct DomTreeBottomUp {
    visiting_stack: Vec<ILBlockIdentifier>,
}

impl Iterator for DomTreeBottomUp {
    type Item = ILBlockIdentifier;
    fn next(&mut self) -> Option<Self::Item> {
        self.visiting_stack.pop()
    }
    fn count(self) -> usize {
        self.visiting_stack.len()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.visiting_stack.len(), Some(self.visiting_stack.len()))
    }
}
impl ExactSizeIterator for DomTreeBottomUp {
    fn len(&self) -> usize {
        self.visiting_stack.len()
    }
}

impl DomTreeBottomUp {
    pub fn new(domtree: &Dominators<ILBlockIdentifier>, cfg: &ControlFlowGraph) -> Self {
        Self {
            visiting_stack: Vec::with_capacity(cfg.graph.node_count()),
        }
        .build_iter(cfg, domtree)
    }

    fn build_iter(
        mut self,
        cfg: &ControlFlowGraph,
        domtree: &Dominators<ILBlockIdentifier>,
    ) -> Self {
        let mut dfs_stack = Vec::with_capacity(cfg.graph.node_count());
        dfs_stack.push(domtree.root());

        self.visiting_stack.push(domtree.root());

        while let Some(visit) = dfs_stack.pop() {
            for d in domtree.immediately_dominated_by(visit) {
                self.visiting_stack.push(d);
                dfs_stack.push(d);
            }
        }
        self
    }
    /// Visit the domtree without consuming the iterator
    pub fn iter(&self) -> impl Iterator<Item = ILBlockIdentifier> {
        self.visiting_stack.iter().copied()
    }
}

/// This iterator allows you to visit each node in the domtree top-down
/// It guarantees for all nodes `n` in the DomTree,
/// that all dominators of `n` are visited before `n` itself is visited.
pub struct DomTreeTopDown {
    visiting_queue: VecDeque<ILBlockIdentifier>,
}

impl DomTreeTopDown {
    pub fn new(cfg: &ControlFlowGraph, domtree: &Dominators<ILBlockIdentifier>) -> Self {
        Self {
            visiting_queue: VecDeque::with_capacity(cfg.graph.node_count()),
        }
        .build_iter(cfg, domtree)
    }
    fn build_iter(
        mut self,
        cfg: &ControlFlowGraph,
        domtree: &Dominators<ILBlockIdentifier>,
    ) -> Self {
        let mut bfs_queue = VecDeque::with_capacity(cfg.graph.node_count());
        bfs_queue.push_back(domtree.root());
        self.visiting_queue.push_back(domtree.root());
        while let Some(n) = bfs_queue.pop_front() {
            for d in domtree.immediately_dominated_by(n) {
                self.visiting_queue.push_back(d);
                bfs_queue.push_back(d);
            }
        }
        self.visiting_queue.make_contiguous();
        self
    }
    /// Visit the domtree without consuming the iterator
    pub fn iter(&self) -> impl Iterator<Item = ILBlockIdentifier> {
        self.visiting_queue.iter().copied()
    }
}

impl Iterator for DomTreeTopDown {
    type Item = ILBlockIdentifier;
    fn next(&mut self) -> Option<Self::Item> {
        self.visiting_queue.pop_front()
    }
    fn count(self) -> usize {
        self.visiting_queue.len()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.visiting_queue.len(), Some(self.visiting_queue.len()))
    }
}
impl ExactSizeIterator for DomTreeTopDown {
    fn len(&self) -> usize {
        self.visiting_queue.len()
    }
}
