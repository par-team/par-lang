//package: core
use num_bigint::BigInt;
use num_integer::Integer;
use par_runtime::external_def;
use par_runtime::primitive::Number;

external_def! {
    @core/Number.{
        Zero_ => number_zero,
        Add => number_add,
        Sub => number_sub,
        Mul => number_mul,
        Div => number_div,
        Neg => number_neg,
    }
}

fn number_zero((): ()) -> Number {
    Number::Zero
}

fn number_add((left, right): (Number, Number)) -> Number {
    match (left, right) {
        (Number::Zero, Number::Zero) => Number::Zero,
        (Number::Zero, Number::Int(y)) => Number::Int(y),
        (Number::Int(x), Number::Zero) => Number::Int(x),
        (Number::Int(x), Number::Int(y)) => Number::Int(x + y),
        (Number::Zero, Number::Float(y)) => Number::Float(y),
        (Number::Float(x), Number::Zero) => Number::Float(x),
        (Number::Float(x), Number::Float(y)) => Number::Float(x + y),
        _ => panic!("Invalid generic number combination"),
    }
}

fn number_sub((left, right): (Number, Number)) -> Number {
    match (left, right) {
        (Number::Zero, Number::Zero) => Number::Zero,
        (Number::Zero, Number::Int(y)) => Number::Int(-y),
        (Number::Int(x), Number::Zero) => Number::Int(x),
        (Number::Int(x), Number::Int(y)) => Number::Int(x - y),
        (Number::Zero, Number::Float(y)) => Number::Float(-y),
        (Number::Float(x), Number::Zero) => Number::Float(x),
        (Number::Float(x), Number::Float(y)) => Number::Float(x - y),
        _ => panic!("Invalid generic number combination"),
    }
}

fn number_mul((left, right): (Number, Number)) -> Number {
    match (left, right) {
        (Number::Zero, Number::Zero) => Number::Zero,
        (Number::Zero, Number::Int(_)) | (Number::Int(_), Number::Zero) => {
            Number::Int(BigInt::ZERO)
        }
        (Number::Int(x), Number::Int(y)) => Number::Int(x * y),
        // Multiplying by zero keeps NaN and infinities producing NaN.
        (Number::Zero, Number::Float(y)) => Number::Float(0.0 * y),
        (Number::Float(x), Number::Zero) => Number::Float(x * 0.0),
        (Number::Float(x), Number::Float(y)) => Number::Float(x * y),
        _ => panic!("Invalid generic number combination"),
    }
}

fn number_div((left, right): (Number, Number)) -> Number {
    match (left, right) {
        (Number::Zero, Number::Zero) => Number::Zero,
        (Number::Zero, Number::Int(_)) => Number::Int(BigInt::ZERO),
        (Number::Int(_), Number::Zero) => Number::Int(BigInt::ZERO),
        (Number::Int(x), Number::Int(y)) => {
            if y == BigInt::ZERO {
                Number::Int(BigInt::ZERO)
            } else {
                // Rounds down, consistently with `Int.Mod`.
                Number::Int(x.div_floor(&y))
            }
        }
        (Number::Zero, Number::Float(y)) => Number::Float(0.0 / y),
        (Number::Float(x), Number::Zero) => Number::Float(x / 0.0),
        (Number::Float(x), Number::Float(y)) => Number::Float(x / y),
        _ => panic!("Invalid generic number combination"),
    }
}

fn number_neg(value: Number) -> Number {
    match value {
        Number::Zero => Number::Zero,
        Number::Int(value) => Number::Int(-value),
        Number::Float(value) => Number::Float(-value),
    }
}
