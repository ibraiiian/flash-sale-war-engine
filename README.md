# Flash Sale War Barang & Auto-Restock Engine

Backend API flash sale (terinspirasi dari flash sale Blibli) yang dibangun dengan **Laravel Rust** (`laravel-rust` 0.1.x, beta) dan PostgreSQL. Targetnya: ribuan checkout bersamaan dengan **nol overselling**, Idempotency-Key anti double-submit, dan auto-restock lewat durable workflow kalau order tidak dibayar dalam 5 menit.

- Desain lengkap: [`docs/PRD.md`](docs/PRD.md)
- Rencana kerja per tiket: [`docs/TICKETS.md`](docs/TICKETS.md)

## Status

| Tiket | Isi | Status |
|---|---|---|
| FLASH-01 | Setup, migrations, models | ✅ |
| FLASH-02 | Seeder & `GET /api/v1/flash-sales` | ✅ |
| FLASH-03 | Atomic checkout + Idempotency-Key | ✅ |
| FLASH-04 | Payment confirmation | ✅ |
| FLASH-05 | Auto-restock workflow | ✅ |
| FLASH-06 | k6 load test & benchmark | ⏳ |

## Prasyarat

- Rust ≥ 1.99 (`rustup`)
- Docker (untuk PostgreSQL 16)
- Laravel CLI: `curl -fsSL https://laravel.com/install.sh | sh` (opsional, bisa diganti `cargo run --`)

## Menjalankan

```sh
cp .env.example .env
make up          # PostgreSQL di localhost:5432
make migrate     # atau: laravel migrate
laravel serve    # atau: cargo run -- serve
curl localhost:8000/api/healthz
```

Stok dari order yang tidak dibayar baru kembali kalau worker dan scheduler ikut jalan, masing-masing di terminal sendiri:

```sh
laravel queue:work       # workflow expiry per order, boleh lebih dari satu
laravel schedule:work    # sweeper tiap SWEEPER_INTERVAL_SECONDS sebagai jaring pengaman
```

Atau jalankan semuanya di Docker (API, 2 worker, scheduler, PostgreSQL) dengan `make up-app`.

## Quality gate

```sh
make check       # cargo fmt --check, clippy -D warnings, cargo test
```

Test memakai database PostgreSQL yang sama (dari `.env`). Setiap test mendapat salinan database terisolasi dan di-rollback otomatis.

## Jaminan di level database

- `CHECK (available_stock >= 0 AND available_stock <= total_stock)`: stok tidak bisa negatif walaupun ada bug di aplikasi.
- `UNIQUE (user_id, idempotency_key)`: dasar idempotensi checkout.
- Partial unique `(user_id, flash_sale_item_id) WHERE status IN ('PENDING','PAID')`: satu order aktif per user per item.
- `CHECK (total_amount = unit_price * quantity)` dan `CHECK status IN (...)`.

## Lisensi

MIT
