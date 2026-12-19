//! Calling externals with their arguments delivered in different ways, to test that a
//! synchronous external gives the same result whether it runs right away, parked until
//! its arguments come, or as a future.

use std::sync::Arc;

use arcstr::ArcStr;
use futures::task::{FutureObj, Spawn, SpawnError};

use super::{ArgRef, ExternalFn, SyncCx, data_node, get_data, pair_node, value_node};
use crate::data::Data;
use crate::flat::arena::{Arena, Index};
use crate::flat::lock::SpinLock;
use crate::flat::reducer::Reducer;
use crate::flat::runtime::{
    Global, Instance, Linear, Node, Runtime, Shared, SharedHole, Slot, Value,
};
use crate::linker::Linked;

/// When and how the arguments of a test call arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// All before the call, so a synchronous external runs right away.
    Ready,
    /// Some after the call.
    Late(Late, Through),
}

/// Which arguments arrive after the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Late {
    /// Only the very last leaf, so a synchronous external reads everything else
    /// before it gets stuck.
    LastLeaf,
    /// All arguments.
    All,
}

/// How late arguments arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Through {
    /// Through variables, so a synchronous external parks on them.
    Variable,
    /// Through shared holes, so a synchronous external runs as a future.
    ShareHole,
}

impl Delivery {
    pub const ALL: [Delivery; 5] = [
        Delivery::Ready,
        Delivery::Late(Late::LastLeaf, Through::Variable),
        Delivery::Late(Late::All, Through::Variable),
        Delivery::Late(Late::LastLeaf, Through::ShareHole),
        Delivery::Late(Late::All, Through::ShareHole),
    ];
}

#[derive(Debug)]
pub struct Call {
    pub result: Data,
    /// Whether the call ran in the reducer, not as a future.
    pub sync: bool,
    /// Whether the call was parked.
    pub parked: bool,
    /// How many of the variables the arguments went through still hold something afterwards.
    pub left_behind: usize,
}

/// Calls `ext` with `args`, delivered as `delivery` says, and returns what it produced.
pub fn call(ext: ExternalFn, args: &[Data], delivery: Delivery) -> Call {
    let mut arena = Arena::default();
    let builtin_signals = ["less", "equal", "greater", "false", "true", "none", "some"];
    for label in builtin_signals {
        arena.intern(&ArcStr::from(label));
    }
    for arg in args {
        intern_labels(&mut arena, arg);
    }
    // Arguments that are there sit in the slots of an instance, as they do in a running net.
    let leaves = args.iter().map(count_leaves).sum::<usize>();
    let variables = (0..leaves)
        .map(|i| arena.alloc(Global::Variable(i)))
        .collect();
    let arena = Arc::new(arena);

    let mut builder = Builder {
        arena: &arena,
        late_leaf: match delivery {
            Delivery::Late(Late::LastLeaf, _) => leaves.checked_sub(1),
            _ => None,
        },
        instance: Instance::new(leaves),
        variables,
        late_slots: vec![],
        through: match delivery {
            Delivery::Late(_, through) => through,
            Delivery::Ready => Through::Variable,
        },
        leaves: 0,
        redexes: vec![],
    };
    let args: Vec<_> = args
        .iter()
        .map(|arg| {
            let node = builder.node(arg);
            match delivery {
                Delivery::Late(Late::All, _) => builder.delay(node),
                _ => node,
            }
        })
        .collect();
    let late = builder.redexes;
    let instance = builder.instance;
    let late_slots = builder.late_slots;

    let result = Arc::new(Slot::new());
    let mut spine = Node::Linear(Linear::Variable(result.clone()));
    for arg in args.into_iter().rev() {
        spine = pair_node(arg, spine);
    }

    let mut runtime = Runtime::from(arena);
    // Redexes are reduced last in, first out, so the late ones go in first.
    runtime.redexes.extend(late);
    runtime
        .redexes
        .push((value_node(Value::ExternalFn(ext)), spine));

    let (mut reducer, net) = Reducer::from(runtime, Arc::new(NoSpawn), false);
    drop(net);
    futures::executor::block_on(reducer.run());

    let result = result.take().expect("the call didn't produce anything");
    let cx = SyncCx::new(&mut reducer.runtime);
    let result = get_data(&cx, ArgRef::Node(&result), usize::MAX)
        .unwrap_or_else(|_| panic!("the call didn't produce data"));
    let left_behind = instance
        .slots()
        .iter()
        .chain(late_slots.iter().map(|slot| &**slot));
    Call {
        left_behind: left_behind.filter(|slot| slot.take().is_some()).count(),
        result,
        sync: reducer.runtime.rewrites.ext_sync > 0,
        parked: reducer.runtime.rewrites.ext_park > 0,
    }
}

struct Builder<'a> {
    arena: &'a Arena<Linked>,
    late_leaf: Option<usize>,
    /// Holds the arguments that are there before the call, one leaf per slot.
    instance: Instance,
    variables: Vec<Index<Linked, Global<Linked>>>,
    /// The variables that late arguments arrive through.
    late_slots: Vec<Arc<Slot<Linked>>>,
    through: Through,
    leaves: usize,
    redexes: Vec<(Node<Linked>, Node<Linked>)>,
}

impl Builder<'_> {
    fn node(&mut self, data: &Data) -> Node<Linked> {
        match data {
            Data::Unit | Data::Primitive(_) => {
                let node = data_node(self.arena, data);
                let leaf = self.leaves;
                self.leaves += 1;
                if self.late_leaf == Some(leaf) {
                    self.delay(node)
                } else {
                    self.instance.slots()[leaf].put(node);
                    Node::Global(self.instance.clone(), self.variables[leaf])
                }
            }
            Data::Either(label, payload) => value_node(Value::Either(
                self.arena.interned(label).unwrap(),
                self.node(payload),
            )),
            Data::Pair(first, rest) => {
                let first = self.node(first);
                pair_node(first, self.node(rest))
            }
        }
    }

    /// Makes `node` arrive after the call.
    fn delay(&mut self, node: Node<Linked>) -> Node<Linked> {
        match self.through {
            Through::Variable => {
                let slot = Arc::new(Slot::new());
                self.late_slots.push(slot.clone());
                self.redexes
                    .push((Node::Linear(Linear::Variable(slot.clone())), node));
                Node::Linear(Linear::Variable(slot))
            }
            Through::ShareHole => {
                let hole = Arc::new(SpinLock::new(SharedHole::Unfilled(vec![])));
                self.redexes
                    .push((Node::Linear(Linear::ShareHole(hole.clone())), node));
                Node::Shared(Shared::Async(hole))
            }
        }
    }
}

fn count_leaves(data: &Data) -> usize {
    match data {
        Data::Unit | Data::Primitive(_) => 1,
        Data::Either(_, payload) => count_leaves(payload),
        Data::Pair(first, rest) => count_leaves(first) + count_leaves(rest),
    }
}

fn intern_labels(arena: &mut Arena<Linked>, data: &Data) {
    match data {
        Data::Unit | Data::Primitive(_) => {}
        Data::Either(label, payload) => {
            arena.intern(label);
            intern_labels(arena, payload);
        }
        Data::Pair(first, rest) => {
            intern_labels(arena, first);
            intern_labels(arena, rest);
        }
    }
}

struct NoSpawn;

impl Spawn for NoSpawn {
    fn spawn_obj(&self, _future: FutureObj<'static, ()>) -> Result<(), SpawnError> {
        Err(SpawnError::shutdown())
    }
}
