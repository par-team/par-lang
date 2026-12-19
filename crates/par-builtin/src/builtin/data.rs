//package: core
use std::cmp::Ordering;

use par_runtime::data::Data;
use par_runtime::external_def;
use par_runtime::primitive::ParString;

external_def! {
    @core/Data.{
        ToString => data_to_string,
        Compare => data_compare,
    }
}

fn data_to_string(value: Data) -> ParString {
    value.to_string().into()
}

fn data_compare((left, right): (Data, Data)) -> Ordering {
    left.cmp(&right)
}
