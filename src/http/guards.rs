use laravel::auth::{Authenticatable, RequestGuard};
use laravel::container::singleton;
use laravel::hash::PasswordHash;
use laravel::prelude::*;

use crate::support::FlashSaleError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthUser {
    pub id: i64,
}

impl Authenticatable for AuthUser {
    type Id = i64;

    fn auth_id(&self) -> i64 {
        self.id
    }

    fn auth_password(&self) -> Option<&PasswordHash> {
        None
    }

    fn remember_token(&self) -> Option<&str> {
        None
    }
}

#[singleton]
pub struct HeaderUserGuard;

impl RequestGuard for HeaderUserGuard {
    type User = AuthUser;

    async fn user(&self, request: &Request) -> laravel::Result<Option<AuthUser>> {
        let Some(raw) = request.header("x-user-id") else {
            return Err(FlashSaleError::Unauthenticated.into());
        };

        let Ok(id) = raw.trim().parse::<i64>() else {
            return Err(FlashSaleError::Unauthenticated.into());
        };

        if id <= 0 {
            return Err(FlashSaleError::Unauthenticated.into());
        }

        Ok(Some(AuthUser { id }))
    }
}

