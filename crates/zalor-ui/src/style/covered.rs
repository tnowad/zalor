//! What something lies over (a dialog, or the picture or video viewer) and what that keeps from
//! whoever reads the accessibility tree.

use std::collections::{HashMap, HashSet};

use egui::accesskit::{Live, Node, NodeId, Role, TreeUpdate};
use egui::{Context, LayerId, Memory, Order, ViewportId};

/// Whether `layer` lies under the dialog on top, or under `viewer`.
pub(crate) fn is_covered(memory: &Memory, layer: LayerId, viewer: Option<LayerId>) -> bool {
    !memory.allows_interaction(layer) || viewer.is_some_and(|front| below(memory, layer, front))
}

pub(crate) fn below(memory: &Memory, layer: LayerId, front: LayerId) -> bool {
    if layer.order != front.order {
        return layer.order < front.order;
    }
    let at = |wanted| memory.layer_ids().position(|l| l == wanted);
    at(layer) < at(front)
}

/// Whether each widget of a window's pass is covered. To be asked while egui's memory is that
/// window's: during its pass (`ended` false), or after it for the root window.
pub(crate) fn covered_widgets(
    ctx: &Context,
    viewport: ViewportId,
    viewer: Option<LayerId>,
    ended: bool,
) -> HashMap<NodeId, bool> {
    let layers: Vec<(NodeId, LayerId)> = ctx.viewport_for(viewport, |v| {
        let pass = if ended { &v.prev_pass } else { &v.this_pass };
        let widgets = &pass.widgets;
        widgets
            .layer_ids()
            .flat_map(|layer| widgets.get_layer(layer))
            .map(|w| (w.id.accesskit_id(), w.layer_id))
            .collect()
    });
    // Within a pass egui still names the dialog of the pass before: one that is gone by now
    // covers nothing, and what is under it is looked at again.
    let gone = !ended
        && ctx.memory(Memory::top_modal_layer).is_some_and(|modal| {
            modal.order == Order::Foreground && !layers.iter().any(|(_, l)| *l == modal)
        });
    if gone {
        ctx.request_repaint();
    }
    ctx.memory(|m| {
        layers
            .into_iter()
            .map(|(id, layer)| {
                let covered = if gone {
                    viewer.is_some_and(|front| below(m, layer, front))
                } else {
                    is_covered(m, layer, viewer)
                };
                (id, covered)
            })
            .collect()
    })
}

/// Takes what is hidden or covered out of the tree of the pass just drawn, for every system
/// alike, and returns what is left to act on.
pub(crate) fn cut_tree(covered: HashMap<NodeId, bool>, update: &mut TreeUpdate) -> HashSet<NodeId> {
    let Some(root) = update.tree.as_ref().map(|t| t.root) else {
        return HashSet::new();
    };
    let mut cut = Cut {
        left: update.nodes.iter().cloned().collect(),
        covered,
        kept: HashMap::new(),
        reachable: HashSet::new(),
    };
    cut.node(root, false, true);
    update
        .nodes
        .retain_mut(|(id, node)| match cut.kept.remove(id) {
            Some(kept) => {
                *node = kept;
                true
            }
            None => false,
        });
    if !cut.reachable.contains(&update.focus) {
        update.focus = root;
    }
    cut.reachable
}

struct Cut {
    left: HashMap<NodeId, Node>,
    covered: HashMap<NodeId, bool>,
    kept: HashMap<NodeId, Node>,
    reachable: HashSet<NodeId>,
}

impl Cut {
    /// Whether `id` stays. A node without a widget of its own is as covered as its parent.
    fn node(&mut self, id: NodeId, above: bool, root: bool) -> bool {
        let Some(mut node) = self.left.remove(&id) else {
            return false;
        };
        if node.is_hidden() && !root {
            return false;
        }
        // What the app says aloud (its live regions) is not part of what is covered.
        let said = node.live().is_some_and(|l| l != Live::Off);
        let covered = !root && !said && self.covered.get(&id).copied().unwrap_or(above);
        let children: Vec<NodeId> = node
            .children()
            .iter()
            .copied()
            .filter(|c| self.node(*c, covered, false))
            .collect();
        if covered {
            if children.is_empty() {
                return false;
            }
            // Something in front hangs below it: only the way there stays.
            let mut way = Node::new(Role::GenericContainer);
            if let Some(bounds) = node.bounds() {
                way.set_bounds(bounds);
            }
            if let Some(transform) = node.transform() {
                way.set_transform(*transform);
            }
            node = way;
        } else {
            self.reachable.insert(id);
        }
        node.set_children(children);
        self.kept.insert(id, node);
        true
    }
}
