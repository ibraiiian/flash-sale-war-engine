use laravel::prelude::*;
use sha2::{Digest, Sha256};

use crate::support::FlashSaleError;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    pub fn parse(raw: Option<&str>) -> laravel::Result<Self> {
        let Some(value) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
            return Err(FlashSaleError::IdempotencyKeyMissing.into());
        };

        let valid_length = (8..=64).contains(&value.len());
        let valid_chars = value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');

        if !valid_length || !valid_chars {
            return Err(FlashSaleError::IdempotencyKeyInvalid.into());
        }

        Ok(Self(value.to_owned()))
    }

    pub fn from_request(request: &Request) -> laravel::Result<Self> {
        Self::parse(request.header("idempotency-key"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// SHA-256 hex digest of the canonical key-sorted checkout JSON payload...
pub fn canonical_checkout_hash(flash_sale_item_id: i64, quantity: i16) -> String {
    let canonical = format!(r#"{{"flash_sale_item_id":{flash_sale_item_id},"quantity":{quantity}}}"#);

    hex::encode(Sha256::digest(canonical.as_bytes()))
}
