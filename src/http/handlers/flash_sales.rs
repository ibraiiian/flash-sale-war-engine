use laravel::auth::Authenticated;
use laravel::db;
use laravel::model::Model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{InvalidInput, Validate, ValidationError};
use serde::{Deserialize, Serialize};

use crate::http::guards::AuthUser;
use crate::models::FlashSaleItem;
use crate::support::Rupiah;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "lowercase")]
pub enum SaleFilter {
    #[default]
    Active,
    Upcoming,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SaleStatus {
    Active,
    Upcoming,
    Ended,
}

#[laravel::input]
pub struct ListFlashSalesQuery {
    pub status: SaleFilter,
    #[validate(min_value(1))]
    pub page: u32,
    #[validate(min_value(1), max_value(100))]
    pub per_page: u8,
}

#[derive(Debug, Serialize, db::FromRow)]
pub struct FlashSaleItemResource {
    pub id: i64,
    pub sku: String,
    pub name: String,
    pub original_price: Rupiah,
    pub flash_price: Rupiah,
    pub total_stock: i32,
    pub available_stock: i32,
    pub max_qty_per_user: i16,
    pub starts_at: Timestamp,
    pub ends_at: Timestamp,
    pub sale_status: SaleStatus,
}

#[derive(Debug, Serialize)]
pub struct PaginationMeta {
    pub page: u32,
    pub per_page: u8,
    pub total: u64,
}

#[derive(Debug, Serialize)]
pub struct FlashSaleListResponse {
    pub data: Vec<FlashSaleItemResource>,
    pub meta: PaginationMeta,
}

pub async fn index(_user: Authenticated<AuthUser>, request: Request) -> laravel::Result<Json<FlashSaleListResponse>> {
    let query = parse_query(&request).await?;

    let base = match query.status {
        SaleFilter::Active => db::table(FlashSaleItem::META.table)
            .filter(db::raw!("timezone('UTC', now()) BETWEEN starts_at AND ends_at")),
        SaleFilter::Upcoming => {
            db::table(FlashSaleItem::META.table).filter(db::raw!("timezone('UTC', now()) < starts_at"))
        }
        SaleFilter::All => db::table(FlashSaleItem::META.table),
    };

    let total = base.count().await?;

    let sale_status = db::raw!(
        "CASE \
            WHEN timezone('UTC', now()) < starts_at THEN 'UPCOMING' \
            WHEN timezone('UTC', now()) > ends_at THEN 'ENDED' \
            ELSE 'ACTIVE' \
         END"
    )
    .alias("sale_status");

    let items: Vec<FlashSaleItemResource> = base
        .select((
            FlashSaleItem::id,
            FlashSaleItem::sku,
            FlashSaleItem::name,
            FlashSaleItem::original_price,
            FlashSaleItem::flash_price,
            FlashSaleItem::total_stock,
        ))
        .add_select((
            FlashSaleItem::available_stock,
            FlashSaleItem::max_qty_per_user,
            FlashSaleItem::starts_at,
            FlashSaleItem::ends_at,
            sale_status,
        ))
        .order_by(FlashSaleItem::starts_at.asc())
        .order_by(FlashSaleItem::id.asc())
        .for_page(u64::from(query.page), u64::from(query.per_page))
        .get()
        .await?;

    Ok(Json(FlashSaleListResponse {
        data: items,
        meta: PaginationMeta {
            page: query.page,
            per_page: query.per_page,
            total,
        },
    }))
}

// `#[laravel::query]` drops invalid values on defaulted fields instead of returning 422,
// so query parameters are parsed strictly here and checked with `Validate::validate()`...
async fn parse_query(request: &Request) -> laravel::Result<ListFlashSalesQuery> {
    let mut raw_status: Option<&str> = None;
    let mut raw_page: Option<&str> = None;
    let mut raw_per_page: Option<&str> = None;

    if let Some(raw_query) = request.uri().query() {
        for pair in raw_query.split('&').filter(|segment| !segment.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));

            match key {
                "status" => raw_status = Some(value),
                "page" => raw_page = Some(value),
                "per_page" => raw_per_page = Some(value),
                _ => {}
            }
        }
    }

    let mut errors = InvalidInput::new();

    let status = match raw_status.map(str::trim) {
        None => SaleFilter::Active,
        Some("active") => SaleFilter::Active,
        Some("upcoming") => SaleFilter::Upcoming,
        Some("all") => SaleFilter::All,
        Some(_) => {
            errors.add("status", "The status field must be one of: active, upcoming, all.");
            SaleFilter::Active
        }
    };

    let page = match raw_page.map(str::trim) {
        None => 1,
        Some(value) => match value.parse::<u32>() {
            Ok(parsed) => parsed,
            Err(_) => {
                errors.add("page", "The page field must be a positive integer.");
                1
            }
        },
    };

    let per_page = match raw_per_page.map(str::trim) {
        None => 20,
        Some(value) => match value.parse::<u8>() {
            Ok(parsed) => parsed,
            Err(_) => {
                errors.add("per_page", "The per_page field must be an integer between 1 and 100.");
                20
            }
        },
    };

    let query = ListFlashSalesQuery { status, page, per_page };

    match query.validate().await {
        Ok(()) => {}
        Err(ValidationError::Invalid(rule_errors)) => {
            for (field, messages) in rule_errors.errors() {
                if !errors.errors().contains_key(field) {
                    for message in messages {
                        errors.add(field, message);
                    }
                }
            }
        }
        Err(ValidationError::Failed(error)) => return Err(error),
    }

    if !errors.is_empty() {
        return Err(errors.into());
    }

    Ok(query)
}
