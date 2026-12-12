use crate::api::Value;
use crate::math::sin;

pub fn evaluate(value: Value) -> Value {
    Value::from(sin(value.into()))
}
