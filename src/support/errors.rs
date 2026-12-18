use laravel::errors::Status;

#[derive(Debug, thiserror::Error, Status)]
pub enum FlashSaleError {
    #[error("Header X-User-Id wajib diisi dengan angka positif")]
    #[status(401)]
    Unauthenticated,

    #[error("Header Idempotency-Key wajib diisi")]
    #[status(400)]
    IdempotencyKeyMissing,

    #[error("Idempotency-Key harus 8-64 karakter [A-Za-z0-9_-]")]
    #[status(400)]
    IdempotencyKeyInvalid,

    #[error("Idempotency-Key sudah dipakai dengan request yang berbeda")]
    #[status(422)]
    IdempotencyKeyReused,

    #[error("Item flash sale tidak ditemukan")]
    #[status(404)]
    ItemNotFound,

    #[error("Stok flash sale habis")]
    #[status(409)]
    SoldOut,

    #[error("Anda sudah memiliki order aktif untuk item ini")]
    #[status(409)]
    AlreadyOrdered,

    #[error("Flash sale belum dimulai atau sudah berakhir")]
    #[status(409)]
    SaleNotActive,

    #[error("Order tidak ditemukan")]
    #[status(404)]
    OrderNotFound,

    #[error("Order sudah dibayar")]
    #[status(409)]
    OrderAlreadyPaid,

    #[error("Order sudah kedaluwarsa")]
    #[status(410)]
    OrderExpired,

    #[error("payment_ref sudah dipakai order lain")]
    #[status(409)]
    PaymentRefConflict,

    #[error("Content-Type harus application/json")]
    #[status(415)]
    UnsupportedMediaType,

    #[error("Server sedang sibuk, silakan coba lagi")]
    #[status(503)]
    ServiceBusy,
}

impl FlashSaleError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unauthenticated => "UNAUTHENTICATED",
            Self::IdempotencyKeyMissing => "IDEMPOTENCY_KEY_MISSING",
            Self::IdempotencyKeyInvalid => "IDEMPOTENCY_KEY_INVALID",
            Self::IdempotencyKeyReused => "IDEMPOTENCY_KEY_REUSED",
            Self::ItemNotFound => "ITEM_NOT_FOUND",
            Self::SoldOut => "SOLD_OUT",
            Self::AlreadyOrdered => "ALREADY_ORDERED",
            Self::SaleNotActive => "SALE_NOT_ACTIVE",
            Self::OrderNotFound => "ORDER_NOT_FOUND",
            Self::OrderAlreadyPaid => "ORDER_ALREADY_PAID",
            Self::OrderExpired => "ORDER_EXPIRED",
            Self::PaymentRefConflict => "PAYMENT_REF_CONFLICT",
            Self::UnsupportedMediaType => "UNSUPPORTED_MEDIA_TYPE",
            Self::ServiceBusy => "SERVICE_BUSY",
        }
    }
}
