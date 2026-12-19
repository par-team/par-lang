//! Checks that the synchronous builtins give the same results whether they run right away,
//! parked until their arguments come, or as futures.

use num_bigint::BigInt;
use par_runtime::data::Data;
use par_runtime::external::testing::{Delivery, Through, call};
use par_runtime::primitive::{Number, Primitive};
use par_runtime::registry::{DefinitionRef, PackageRef, get_external_fn};

#[track_caller]
fn check(module: &'static str, name: &'static str, args: &[Data], expected: Data) {
    let ext = get_external_fn(
        &DefinitionRef {
            package: PackageRef::CORE,
            path: &[],
            module,
            name,
        }
        .into(),
    )
    .unwrap_or_else(|| panic!("{module}.{name} isn't registered"));
    for delivery in Delivery::ALL {
        let call = call(ext, args, delivery);
        assert_eq!(
            call.result, expected,
            "{module}.{name} with arguments delivered {delivery:?}"
        );
        let (sync, parked) = match delivery {
            Delivery::Ready => (true, false),
            Delivery::Late(_, Through::Variable) => (true, true),
            Delivery::Late(_, Through::ShareHole) => (false, false),
        };
        assert_eq!(
            (call.sync, call.parked),
            (sync, parked),
            "{module}.{name} with arguments delivered {delivery:?}: (sync, parked)"
        );
        assert_eq!(
            call.left_behind, 0,
            "{module}.{name} with arguments delivered {delivery:?}: variables left filled"
        );
    }
}

fn num(number: Number) -> Data {
    Data::Primitive(Primitive::Number(number))
}

fn int(value: i64) -> Data {
    num(Number::Int(BigInt::from(value)))
}

fn float(value: f64) -> Data {
    num(Number::Float(value))
}

fn string(value: &'static str) -> Data {
    Data::Primitive(Primitive::string(value.into()))
}

fn pair(first: Data, rest: Data) -> Data {
    Data::Pair(Box::new(first), Box::new(rest))
}

fn signal(label: &'static str, payload: Data) -> Data {
    Data::Either(label.into(), Box::new(payload))
}

#[test]
fn number() {
    check("Number", "Zero_", &[Data::Unit], num(Number::Zero));
    check("Number", "Add", &[pair(int(2), int(3))], int(5));
    check(
        "Number",
        "Add",
        &[pair(num(Number::Zero), float(1.5))],
        float(1.5),
    );
    check("Number", "Sub", &[pair(int(2), int(5))], int(-3));
    check("Number", "Mul", &[pair(float(1.5), float(2.0))], float(3.0));
    check("Number", "Div", &[pair(int(-7), int(2))], int(-4));
    check("Number", "Div", &[pair(int(1), int(0))], int(0));
    check("Number", "Neg", &[int(3)], int(-3));
}

#[test]
fn data() {
    let less = signal("less", Data::Unit);
    let equal = signal("equal", Data::Unit);
    let greater = signal("greater", Data::Unit);
    check("Data", "Compare", &[pair(int(1), int(2))], less);
    check("Data", "Compare", &[pair(string("a"), string("a"))], equal);
    let left = pair(signal("ok", int(2)), string("b"));
    let right = pair(signal("ok", int(1)), string("c"));
    check("Data", "Compare", &[pair(left.clone(), right)], greater);
    let shown = string(Box::leak(left.to_string().into_boxed_str()));
    check("Data", "ToString", &[left], shown);
}

#[test]
fn nat() {
    check("Nat", "Mod", &[int(7), int(3)], int(1));
    check("Nat", "Mod", &[int(7), int(0)], int(0));
    check("Nat", "Min", &[int(7), int(3)], int(3));
    check("Nat", "Max", &[int(3), int(-5)], int(3));
    check("Nat", "Clamp", &[int(-4), int(1), int(9)], int(1));
    check("Nat", "Pow", &[int(2), int(10)], int(1024));
    check(
        "Nat",
        "FromString",
        &[string("42")],
        signal("some", int(42)),
    );
    check(
        "Nat",
        "FromString",
        &[string("-1")],
        signal("none", Data::Unit),
    );
}

#[test]
fn int_() {
    check("Int", "Mod", &[int(-7), int(3)], int(2));
    check("Int", "Min", &[int(-7), int(3)], int(-7));
    check("Int", "Max", &[int(-7), int(3)], int(3));
    check("Int", "Clamp", &[int(12), int(-1), int(9)], int(9));
    check("Int", "Pow", &[int(-2), int(3)], int(-8));
    check("Int", "Abs", &[int(-5)], int(5));
    check(
        "Int",
        "FromString",
        &[string("-12")],
        signal("some", int(-12)),
    );
    check(
        "Int",
        "FromString",
        &[string("x")],
        signal("none", Data::Unit),
    );
}
