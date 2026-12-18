//package: core
use arcstr::literal;
use num_bigint::{BigInt, BigUint};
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
        module: "Int",
        name: "Int"
    },
    doc: r"A primitive type representing an arbitrary-precision integer.",
    typ: Type::Primitive(Span::None, PrimitiveType::Int)
});

external_def! {
    @core/Int.{
        Mod => int_mod,
        Min => int_min,
        Max => int_max,
        Abs => int_abs,
        Clamp => int_clamp,
        Pow => int_pow,
        Range => int_range,
        FromString => int_from_string,
    }
}

fn int_mod(x: BigInt, y: BigUint) -> BigUint {
    if y.is_zero() {
        BigUint::ZERO
    } else {
        let modulus = num_integer::mod_floor(x, BigInt::from(y));
        BigUint::try_from(modulus)
            .expect("y is always positive so the result should always be positive")
    }
}

fn int_min(x: BigInt, y: BigInt) -> BigInt {
    x.min(y)
}

fn int_max(x: BigInt, y: BigInt) -> BigInt {
    x.max(y)
}

fn int_clamp(int: BigInt, min: BigInt, max: BigInt) -> BigInt {
    int.min(max).max(min)
}

fn int_pow(base: BigInt, exponent: BigUint) -> BigInt {
    base.pow(exponent)
}

fn int_abs(int: BigInt) -> BigUint {
    let (_sign, magnitude) = int.into_parts();
    magnitude
}

async fn int_range(mut handle: Handle) {
    let lo = handle.receive().int().await;
    let hi = handle.receive().int().await;

    let mut i = lo;
    while i < hi {
        handle.signal(literal!("item"));
        handle.send().provide_int(i.clone());
        i += 1;
    }
    handle.signal_break(literal!("end"));
}

fn int_from_string(string: ParString) -> Option<BigInt> {
    string.as_str().parse().ok()
}
