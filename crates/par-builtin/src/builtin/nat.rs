//package: core
use arcstr::literal;
use num_bigint::{BigInt, BigUint};

use num_integer::Integer;
use num_traits::{Pow, Zero};
use par_core::frontend::{ExternalTypeDef, PrimitiveType, Type};
use par_core::source::Span;
use par_runtime::external_def;
use par_runtime::primitive::ParString;
use par_runtime::readback::Handle;
use par_runtime::registry::{DefinitionRef, PackageRef};

inventory::submit!(ExternalTypeDef {
    path: DefinitionRef {
        package: PackageRef::CORE,
        path: &[],
        module: "Nat",
        name: "Nat"
    },
    doc: r"A primitive type representing an arbitrary-precision natural number.",
    typ: Type::Primitive(Span::None, PrimitiveType::Nat)
});

external_def! {
    @core/Nat.{
        Mod => nat_mod,
        Min => nat_min,
        Max => nat_max,
        Clamp => nat_clamp,
        Pow => nat_pow,
        Repeat => nat_repeat,
        RepeatLazy => nat_repeat_lazy,
        Range => nat_range,
        FromString => nat_from_string,
    }
}

fn nat_mod(x: BigUint, y: BigUint) -> BigUint {
    if y.is_zero() { y } else { x % y }
}

fn nat_min(x: BigUint, y: BigUint) -> BigUint {
    x.min(y)
}

fn nat_max(x: BigUint, y: BigInt) -> BigUint {
    // max of int and nat is always nat, so we can ignore the sign.
    let (_sign, max) = BigInt::from(x).max(y).into_parts();
    max
}

fn nat_clamp(int: BigInt, min: BigUint, max: BigUint) -> BigUint {
    // int clamped to two nats is always nat, so we can ignore the sign.
    let (_sign, clamped) = int.min(max.into()).max(min.into()).into_parts();
    clamped
}

fn nat_pow(base: BigUint, exponent: BigUint) -> BigUint {
    base.pow(exponent)
}

async fn nat_repeat(mut handle: Handle) {
    let mut n = handle.receive().nat().await;
    while n > BigUint::ZERO {
        handle.signal(literal!("step"));
        n.dec();
    }
    handle.signal_break(literal!("end"));
}

async fn nat_repeat_lazy(mut handle: Handle) {
    let n = handle.receive().nat().await;
    nat_repeat_lazy_inner(handle, n);
}

fn nat_repeat_lazy_inner(mut handle: Handle, n: BigUint) {
    if n > BigUint::ZERO {
        handle.signal(literal!("step"));
        handle.provide_box(move |mut handle| {
            let n = &n - 1u32;
            async move {
                match handle.case().await.as_str() {
                    "next" => nat_repeat_lazy_inner(handle, n.clone()),
                    _ => unreachable!(),
                }
            }
        });
    } else {
        handle.signal_break(literal!("end"));
    }
}

async fn nat_range(mut handle: Handle) {
    let lo = handle.receive().nat().await;
    let hi = handle.receive().nat().await;

    let mut i = lo;
    while i < hi {
        handle.signal(literal!("item"));
        handle.send().provide_nat(i.clone());
        i += 1u32;
    }
    handle.signal_break(literal!("end"));
}

fn nat_from_string(string: ParString) -> Option<BigUint> {
    string.as_str().parse().ok()
}
