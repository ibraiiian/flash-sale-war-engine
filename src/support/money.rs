use laravel::prelude::*;
use serde::{Deserialize, Serialize};

/// Whole rupiah. Money never touches floating point...
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Newtype)]
#[serde(transparent)]
pub struct Rupiah(pub i64);

impl Rupiah {
    pub fn times(self, quantity: i16) -> Rupiah {
        Rupiah(self.0 * i64::from(quantity))
    }
}
