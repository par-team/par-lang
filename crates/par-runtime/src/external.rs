//! External functions, and synchronous ones in particular.
//!
//! An external is either an async function of a [`Handle`], which can do anything a handle
//! can, or a plain synchronous function from its arguments to its result:
//!
//! ```ignore
//! fn nat_mod(x: BigUint, y: BigUint) -> BigUint { ... }
//! ```
//!
//! Both are registered the same way, with [`external_def!`](crate::external_def).
//!
//! A synchronous function only computes a result from its arguments, so the runtime can call it
//! right away, inside its reduction loop, if all of its arguments are already there. If one
//! isn't, the runtime parks the call until the argument comes, or runs the very same function as
//! an ordinary external future, which waits for the arguments through a [`Handle`]. Both ways of
//! calling it are derived from its argument and result types, through [`Input`] and [`Output`],
//! so each builtin is written once.
//!
//! A synchronous call reads its arguments where they are in the net, without changing anything,
//! so a call that can't run yet leaves no trace. Once it has them all, it takes its continuation
//! off the node it was called with, and links its result to it.

use std::cmp::Ordering;
use std::fmt::Debug;
use std::future::Future;
use std::marker::PhantomData;

use arcstr::{ArcStr, literal};
use bytes::Bytes;
use num_bigint::{BigInt, BigUint};

use crate::data::Data;
use crate::flat::arena::{Arena, Index};
use crate::flat::runtime::{
    ExternalFnRet, Global, Instance, Linear, Linker, Node, Runtime, Shared, SharedHole, SyncShared,
    Value,
};
use crate::linker::Linked;
use crate::primitive::{Number, ParString, Primitive};
use crate::readback::Handle;

#[doc(hidden)]
pub mod testing;

/// How the runtime calls an external function.
///
/// Made by [`external_def!`](crate::external_def) from an [`ExternalImpl`].
#[derive(Clone, Copy)]
pub struct ExternalFn {
    /// Runs the function as a future, with a handle to the node it's called with.
    pub call_async: fn(Handle) -> ExternalFnRet,
    /// Runs the function right away, if it can.
    pub call_sync: fn(&mut SyncCx, Node<Linked>) -> SyncOutcome,
}

impl Debug for ExternalFn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternalFn({:p})", self.call_async as *const ())
    }
}

/// The outcome of [`ExternalFn::call_sync`].
pub enum SyncOutcome {
    /// The call is done, and its result is linked to its continuation.
    Done,
    /// The call can't be done right away. Carries back the node it was called with, untouched,
    /// and what's missing.
    Pending(Node<Linked>, Missing),
}

/// Why a synchronous call can't run right away.
pub enum Missing {
    /// Part of an argument is in this variable, which isn't filled yet.
    Variable(Node<Linked>),
    /// Part of an argument isn't there for another reason, or isn't the expected kind of value,
    /// or the function isn't synchronous. The call runs as a future instead.
    Other,
}

/// What a synchronous call can do with the net: look at its arguments where they are,
/// and link its result.
pub struct SyncCx<'a> {
    runtime: &'a mut Runtime,
}

/// A part of an argument, looked at where it is in the net.
#[derive(Clone, Copy)]
pub enum ArgRef<'a> {
    Node(&'a Node<Linked>),
    Global(&'a Instance, Index<Linked, Global<Linked>>),
    Shared(&'a Shared<Linked>),
}

/// A value, looked at where it is in the net.
pub enum ValueRef<'a> {
    Break,
    /// The pair `(first) rest`.
    Pair {
        first: ArgRef<'a>,
        rest: ArgRef<'a>,
    },
    Either(Index<Linked, str>, ArgRef<'a>),
    Primitive(&'a Primitive),
    /// A function, which no input takes.
    Function,
}

/// Looks at `value`, whose children are looked at with `arg`.
fn value_ref<'a, P>(
    value: &'a Value<P, Linked>,
    arg: impl Fn(&'a P) -> ArgRef<'a>,
) -> ValueRef<'a> {
    match value {
        Value::Break => ValueRef::Break,
        Value::Pair(rest, first) => ValueRef::Pair {
            first: arg(first),
            rest: arg(rest),
        },
        Value::Either(label, payload) => ValueRef::Either(*label, arg(payload)),
        Value::Primitive(primitive) => ValueRef::Primitive(primitive),
        Value::ExternalFn(_) | Value::ExternalArc(_) => ValueRef::Function,
    }
}

impl<'a> SyncCx<'a> {
    pub(crate) fn new(runtime: &'a mut Runtime) -> Self {
        Self { runtime }
    }

    /// Looks at the value in `arg`, following filled variables, and gives it to `f`.
    /// Changes nothing.
    pub fn peek<R>(
        &self,
        arg: ArgRef<'_>,
        f: impl FnOnce(ValueRef<'_>) -> Result<R, Missing>,
    ) -> Result<R, Missing> {
        match arg {
            ArgRef::Node(node) => match node {
                Node::Global(instance, index) => self.peek(ArgRef::Global(instance, *index), f),
                Node::Linear(Linear::Value(value)) => f(value_ref(value, ArgRef::Node)),
                Node::Linear(Linear::Variable(slot)) => slot.peek(|filled| match filled {
                    Some(node) => self.peek(ArgRef::Node(node), f),
                    None => Err(Missing::Variable(Node::Linear(Linear::Variable(
                        slot.clone(),
                    )))),
                }),
                Node::Shared(shared) => self.peek(ArgRef::Shared(shared), f),
                _ => Err(Missing::Other),
            },
            ArgRef::Global(instance, index) => match self.arena().get(index) {
                Global::Value(value) => {
                    f(value_ref(value, |&child| ArgRef::Global(instance, child)))
                }
                Global::Variable(i) => instance.slots()[*i].peek(|filled| match filled {
                    Some(node) => self.peek(ArgRef::Node(node), f),
                    None => Err(Missing::Variable(Node::Global(instance.clone(), index))),
                }),
                _ => Err(Missing::Other),
            },
            ArgRef::Shared(Shared::Sync(shared)) => match &**shared {
                SyncShared::Value(value) => f(value_ref(value, ArgRef::Shared)),
                SyncShared::Package(..) => Err(Missing::Other),
            },
            ArgRef::Shared(Shared::Async(hole)) => match &*hole.lock() {
                SharedHole::Filled(SyncShared::Value(value)) => f(value_ref(value, ArgRef::Shared)),
                _ => Err(Missing::Other),
            },
        }
    }

    /// Takes the rest of the pair in `node`, which [`SyncCx::peek`] found there, and discards
    /// the first element, which has been read.
    fn rest(&mut self, node: Node<Linked>) -> Node<Linked> {
        let rest = match self.runtime.deref(node) {
            Node::Global(instance, index) => match self.arena().get(index) {
                Global::Value(Value::Pair(rest, first)) => {
                    self.discard_global(&instance, *first);
                    return Node::Global(instance, *rest);
                }
                _ => None,
            },
            Node::Linear(Linear::Value(value)) => match *value {
                Value::Pair(rest, first) => {
                    self.discard(first);
                    return rest;
                }
                _ => None,
            },
            Node::Shared(Shared::Sync(shared)) => match &*shared {
                SyncShared::Value(Value::Pair(rest, _)) => Some(rest.clone()),
                _ => None,
            },
            Node::Shared(Shared::Async(hole)) => match &*hole.lock() {
                SharedHole::Filled(SyncShared::Value(Value::Pair(rest, _))) => Some(rest.clone()),
                _ => None,
            },
            _ => None,
        };
        Node::Shared(rest.expect("checked to be a pair"))
    }

    /// Drops a value that has been read, emptying the variables it goes through. Otherwise,
    /// what they hold would stay in their slots, keeping their instances alive, possibly forever
    /// if it points back into the same instance.
    fn discard(&self, node: Node<Linked>) {
        match node {
            Node::Global(instance, index) => self.discard_global(&instance, index),
            Node::Linear(Linear::Variable(slot)) => {
                if let Some(node) = slot.take() {
                    self.discard(node);
                }
            }
            Node::Linear(Linear::Value(value)) => match *value {
                Value::Pair(rest, first) => {
                    self.discard(first);
                    self.discard(rest);
                }
                Value::Either(_, payload) => self.discard(payload),
                _ => {}
            },
            // Shared values don't go through variables.
            _ => {}
        }
    }

    fn discard_global(&self, instance: &Instance, index: Index<Linked, Global<Linked>>) {
        match self.arena().get(index) {
            Global::Variable(i) => {
                if let Some(node) = instance.slots()[*i].take() {
                    self.discard(node);
                }
            }
            Global::Value(Value::Pair(rest, first)) => {
                self.discard_global(instance, *first);
                self.discard_global(instance, *rest);
            }
            Global::Value(Value::Either(_, payload)) => self.discard_global(instance, *payload),
            _ => {}
        }
    }

    fn arena(&self) -> &Arena<Linked> {
        &self.runtime.arena
    }

    fn provide(&mut self, node: Node<Linked>, value: impl Output) {
        let value = value.into_node(self.arena());
        self.runtime.link(node, value);
    }
}

/// A type that a synchronous external can take as an argument.
pub trait Input: Send + Sized + 'static {
    /// Reads the whole argument in `arg`, if it's all there, without changing anything.
    fn get(cx: &SyncCx, arg: ArgRef<'_>) -> Result<Self, Missing>;

    /// Waits for the whole argument through a handle.
    fn read(handle: Handle) -> impl Future<Output = Self> + Send;
}

/// A type that a synchronous external can return.
pub trait Output: Send + 'static {
    /// Makes a node holding the value.
    fn into_node(self, arena: &Arena<Linked>) -> Node<Linked>;
}

/// A Rust type for Par primitives.
pub trait PrimitiveType: Sized + Send + 'static {
    /// Panics if the primitive is of another type, which means a type error in a builtin.
    fn from_primitive(primitive: Primitive) -> Self;
    fn into_primitive(self) -> Primitive;
}

impl<T: PrimitiveType> Output for T {
    fn into_node(self, _arena: &Arena<Linked>) -> Node<Linked> {
        value_node(Value::Primitive(self.into_primitive()))
    }
}

impl<T: PrimitiveType> Input for T {
    fn get(cx: &SyncCx, arg: ArgRef<'_>) -> Result<Self, Missing> {
        cx.peek(arg, |value| match value {
            ValueRef::Primitive(primitive) => Ok(T::from_primitive(primitive.clone())),
            // Not a primitive at all; leave it to the async path to report.
            _ => Err(Missing::Other),
        })
    }

    async fn read(handle: Handle) -> Self {
        handle.primitive().await
    }
}

impl PrimitiveType for Primitive {
    fn from_primitive(primitive: Primitive) -> Self {
        primitive
    }
    fn into_primitive(self) -> Primitive {
        self
    }
}

impl PrimitiveType for Number {
    fn from_primitive(primitive: Primitive) -> Self {
        match primitive {
            Primitive::Number(number) => number,
            primitive => panic!("Expected a number, got {primitive:?}"),
        }
    }
    fn into_primitive(self) -> Primitive {
        Primitive::Number(self)
    }
}

impl PrimitiveType for BigInt {
    fn from_primitive(primitive: Primitive) -> Self {
        match Number::from_primitive(primitive) {
            Number::Zero => BigInt::ZERO,
            Number::Int(value) => value,
            number => panic!("Expected an Int, got {number:?}"),
        }
    }
    fn into_primitive(self) -> Primitive {
        Primitive::Number(Number::Int(self))
    }
}

impl PrimitiveType for BigUint {
    fn from_primitive(primitive: Primitive) -> Self {
        use num_bigint::Sign::*;
        match Number::from_primitive(primitive) {
            Number::Zero => BigUint::ZERO,
            Number::Int(value) if matches!(value.sign(), NoSign | Plus) => value.into_parts().1,
            number => panic!("Expected a Nat, got {number:?}"),
        }
    }
    fn into_primitive(self) -> Primitive {
        Primitive::Number(Number::Int(self.into()))
    }
}

impl PrimitiveType for f64 {
    fn from_primitive(primitive: Primitive) -> Self {
        match Number::from_primitive(primitive) {
            Number::Zero => 0.0,
            Number::Float(value) => value,
            number => panic!("Expected a Float, got {number:?}"),
        }
    }
    fn into_primitive(self) -> Primitive {
        Primitive::Number(Number::Float(self))
    }
}

impl PrimitiveType for ParString {
    fn from_primitive(primitive: Primitive) -> Self {
        match primitive {
            Primitive::Sequence(value) => value
                .into_string()
                .unwrap_or_else(|value| panic!("Expected a String, got bytes {value:?}")),
            primitive => panic!("Expected a String, got {primitive:?}"),
        }
    }
    fn into_primitive(self) -> Primitive {
        Primitive::string(self)
    }
}

impl PrimitiveType for Bytes {
    fn from_primitive(primitive: Primitive) -> Self {
        match primitive {
            Primitive::Sequence(value) => value.into_bytes(),
            primitive => panic!("Expected Bytes, got {primitive:?}"),
        }
    }
    fn into_primitive(self) -> Primitive {
        Primitive::bytes(self)
    }
}

impl PrimitiveType for char {
    fn from_primitive(primitive: Primitive) -> Self {
        let string = ParString::from_primitive(primitive);
        let mut chars = string.as_str().chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => ch,
            _ => panic!("Expected a Char, got {:?}", string.as_str()),
        }
    }
    fn into_primitive(self) -> Primitive {
        Primitive::string(self.into())
    }
}

impl PrimitiveType for u8 {
    fn from_primitive(primitive: Primitive) -> Self {
        match Bytes::from_primitive(primitive).as_ref() {
            &[byte] => byte,
            bytes => panic!("Expected a Byte, got {bytes:?}"),
        }
    }
    fn into_primitive(self) -> Primitive {
        Primitive::bytes(Bytes::copy_from_slice(&[self]))
    }
}

/// `!`
impl Output for () {
    fn into_node(self, _arena: &Arena<Linked>) -> Node<Linked> {
        value_node(Value::Break)
    }
}

impl Input for () {
    fn get(cx: &SyncCx, arg: ArgRef<'_>) -> Result<Self, Missing> {
        cx.peek(arg, |value| match value {
            ValueRef::Break => Ok(()),
            _ => Err(Missing::Other),
        })
    }

    async fn read(handle: Handle) -> Self {
        handle.continue_()
    }
}

/// `(a) b`
impl<A: Output, B: Output> Output for (A, B) {
    fn into_node(self, arena: &Arena<Linked>) -> Node<Linked> {
        let (a, b) = self;
        pair_node(a.into_node(arena), b.into_node(arena))
    }
}

impl<A: Input, B: Input> Input for (A, B) {
    fn get(cx: &SyncCx, arg: ArgRef<'_>) -> Result<Self, Missing> {
        get_arg(cx, arg, |rest| B::get(cx, rest))
    }

    async fn read(mut handle: Handle) -> Self {
        let a = A::read(handle.receive()).await;
        let b = B::read(handle).await;
        (a, b)
    }
}

/// Data values are taken whole only up to this depth. Deeper ones are left to the async path,
/// which doesn't use the native stack to read them.
const MAX_SYNC_DATA_DEPTH: usize = 32;

impl Output for Data {
    fn into_node(self, arena: &Arena<Linked>) -> Node<Linked> {
        data_node(arena, &self)
    }
}

impl Input for Data {
    fn get(cx: &SyncCx, arg: ArgRef<'_>) -> Result<Self, Missing> {
        get_data(cx, arg, MAX_SYNC_DATA_DEPTH)
    }

    async fn read(handle: Handle) -> Self {
        handle.data().await
    }
}

fn get_data(cx: &SyncCx, arg: ArgRef<'_>, depth: usize) -> Result<Data, Missing> {
    if depth == 0 {
        return Err(Missing::Other);
    }
    cx.peek(arg, |value| match value {
        ValueRef::Break => Ok(Data::Unit),
        ValueRef::Primitive(primitive) => Ok(Data::Primitive(primitive.clone())),
        ValueRef::Either(label, payload) => {
            let payload = get_data(cx, payload, depth - 1)?;
            Ok(Data::Either(
                cx.arena().get_arcstr(label).clone(),
                Box::new(payload),
            ))
        }
        ValueRef::Pair { first, rest } => {
            let first = get_data(cx, first, depth - 1)?;
            Ok(Data::Pair(
                Box::new(first),
                Box::new(get_data(cx, rest, depth - 1)?),
            ))
        }
        // Not data at all; leave it to the async path to report.
        ValueRef::Function => Err(Missing::Other),
    })
}

pub(crate) fn data_node(arena: &Arena<Linked>, data: &Data) -> Node<Linked> {
    match data {
        Data::Unit => value_node(Value::Break),
        Data::Pair(first, rest) => pair_node(data_node(arena, first), data_node(arena, rest)),
        Data::Either(label, payload) => value_node(Value::Either(
            signal_index(arena, label),
            data_node(arena, payload),
        )),
        Data::Primitive(primitive) => value_node(Value::Primitive(primitive.clone())),
    }
}

/// `either { .less!, .equal!, .greater! }`
impl Output for Ordering {
    fn into_node(self, arena: &Arena<Linked>) -> Node<Linked> {
        let label = match self {
            Ordering::Less => literal!("less"),
            Ordering::Equal => literal!("equal"),
            Ordering::Greater => literal!("greater"),
        };
        signal_node(arena, &label, ().into_node(arena))
    }
}

/// `either { .false!, .true! }`
impl Output for bool {
    fn into_node(self, arena: &Arena<Linked>) -> Node<Linked> {
        let label = match self {
            false => literal!("false"),
            true => literal!("true"),
        };
        signal_node(arena, &label, ().into_node(arena))
    }
}

/// `either { .none!, .some a }`
impl<T: Output> Output for Option<T> {
    fn into_node(self, arena: &Arena<Linked>) -> Node<Linked> {
        match self {
            Some(value) => signal_node(arena, &literal!("some"), value.into_node(arena)),
            None => signal_node(arena, &literal!("none"), ().into_node(arena)),
        }
    }
}

fn value_node(value: Value<Node<Linked>, Linked>) -> Node<Linked> {
    Node::Linear(Linear::Value(Box::new(value)))
}

/// The node of the pair `(first) rest`.
fn pair_node(first: Node<Linked>, rest: Node<Linked>) -> Node<Linked> {
    value_node(Value::Pair(rest, first))
}

fn signal_node(arena: &Arena<Linked>, label: &ArcStr, payload: Node<Linked>) -> Node<Linked> {
    value_node(Value::Either(signal_index(arena, label), payload))
}

pub(crate) fn signal_index(arena: &Arena<Linked>, label: &ArcStr) -> Index<Linked, str> {
    arena.interned(label).unwrap_or_else(|| {
        eprintln!(
            "Attempted to signal a non-interned string: `{label}`
                This is most likely a type error with built in definitions.
                Sending an empty signal instead, which will always trigger an `else` branch.
                "
        );
        arena.empty_string()
    })
}

/// Reads the argument `A` in front of the pair in `arg`, which is how a function receives its
/// next argument, and then reads on with `rest`.
fn get_arg<A: Input, R>(
    cx: &SyncCx,
    arg: ArgRef<'_>,
    rest: impl FnOnce(ArgRef<'_>) -> Result<R, Missing>,
) -> Result<(A, R), Missing> {
    cx.peek(arg, |value| match value {
        ValueRef::Pair { first, rest: tail } => Ok((A::get(cx, first)?, rest(tail)?)),
        _ => Err(Missing::Other),
    })
}

/// The end of a call's arguments: anything goes as its continuation.
fn end(_: ArgRef<'_>) -> Result<(), Missing> {
    Ok(())
}

/// A Rust function that can implement an external.
///
/// It's implemented for async functions of a [`Handle`], and for synchronous functions
/// of up to three [`Input`]s, returning an [`Output`]. `Marker` tells them apart.
pub trait ExternalImpl<Marker>: Copy + Send + Sync + 'static {
    fn call_async(self, handle: Handle) -> ExternalFnRet;
    fn call_sync(self, cx: &mut SyncCx, node: Node<Linked>) -> SyncOutcome;
}

#[doc(hidden)]
pub struct AsyncMarker<Fut>(PhantomData<Fut>);

#[doc(hidden)]
pub struct SyncMarker<Args, R>(PhantomData<(Args, R)>);

impl<F, Fut> ExternalImpl<AsyncMarker<Fut>> for F
where
    F: Fn(Handle) -> Fut + Copy + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    fn call_async(self, handle: Handle) -> ExternalFnRet {
        Box::pin(self(handle))
    }

    fn call_sync(self, _cx: &mut SyncCx, node: Node<Linked>) -> SyncOutcome {
        SyncOutcome::Pending(node, Missing::Other)
    }
}

impl<F, A, R> ExternalImpl<SyncMarker<(A,), R>> for F
where
    F: Fn(A) -> R + Copy + Send + Sync + 'static,
    A: Input,
    R: Output,
{
    fn call_async(self, mut handle: Handle) -> ExternalFnRet {
        Box::pin(async move {
            let a = A::read(handle.receive()).await;
            handle.provide(self(a));
        })
    }

    fn call_sync(self, cx: &mut SyncCx, node: Node<Linked>) -> SyncOutcome {
        let (a, ()) = match get_arg::<A, _>(cx, ArgRef::Node(&node), end) {
            Ok(args) => args,
            Err(missing) => return SyncOutcome::Pending(node, missing),
        };
        let ret = cx.rest(node);
        cx.provide(ret, self(a));
        SyncOutcome::Done
    }
}

impl<F, A, B, R> ExternalImpl<SyncMarker<(A, B), R>> for F
where
    F: Fn(A, B) -> R + Copy + Send + Sync + 'static,
    A: Input,
    B: Input,
    R: Output,
{
    fn call_async(self, mut handle: Handle) -> ExternalFnRet {
        Box::pin(async move {
            let a = A::read(handle.receive()).await;
            let b = B::read(handle.receive()).await;
            handle.provide(self(a, b));
        })
    }

    fn call_sync(self, cx: &mut SyncCx, node: Node<Linked>) -> SyncOutcome {
        let args = get_arg::<A, _>(cx, ArgRef::Node(&node), |rest| {
            get_arg::<B, _>(cx, rest, end)
        });
        let (a, (b, ())) = match args {
            Ok(args) => args,
            Err(missing) => return SyncOutcome::Pending(node, missing),
        };
        let node = cx.rest(node);
        let ret = cx.rest(node);
        cx.provide(ret, self(a, b));
        SyncOutcome::Done
    }
}

impl<F, A, B, C, R> ExternalImpl<SyncMarker<(A, B, C), R>> for F
where
    F: Fn(A, B, C) -> R + Copy + Send + Sync + 'static,
    A: Input,
    B: Input,
    C: Input,
    R: Output,
{
    fn call_async(self, mut handle: Handle) -> ExternalFnRet {
        Box::pin(async move {
            let a = A::read(handle.receive()).await;
            let b = B::read(handle.receive()).await;
            let c = C::read(handle.receive()).await;
            handle.provide(self(a, b, c));
        })
    }

    fn call_sync(self, cx: &mut SyncCx, node: Node<Linked>) -> SyncOutcome {
        let args = get_arg::<A, _>(cx, ArgRef::Node(&node), |rest| {
            get_arg::<B, _>(cx, rest, |rest| get_arg::<C, _>(cx, rest, end))
        });
        let (a, (b, (c, ()))) = match args {
            Ok(args) => args,
            Err(missing) => return SyncOutcome::Pending(node, missing),
        };
        let node = cx.rest(node);
        let node = cx.rest(node);
        let ret = cx.rest(node);
        cx.provide(ret, self(a, b, c));
        SyncOutcome::Done
    }
}

/// Makes an [`ExternalFn`] out of an [`ExternalImpl`].
#[doc(hidden)]
#[macro_export]
macro_rules! __external_fn {
    ($f:expr) => {
        $crate::external::ExternalFn {
            call_async: |handle| $crate::external::ExternalImpl::call_async($f, handle),
            call_sync: |cx, node| $crate::external::ExternalImpl::call_sync($f, cx, node),
        }
    };
}
