# PRD — Flash Sale War Barang & Auto-Restock Engine

| | |
|---|---|
| Status | Draft, menunggu review |
| Tanggal | 2026-12-03 |
| Scope | Mini-project backend API (tanpa frontend, tanpa payment gateway asli) |

> **Framework: Laravel Rust (beta, rilis 1 Des 2026, `laravel/rust-framework`, crate `laravel-rust` 0.1.x).** Idiom berikut sudah diverifikasi dari dokumentasi resminya:
> - `#[laravel::input]` untuk validasi input (derive `Deserialize` + `Validate`, aturan lewat `#[validate(...)]`).
> - `laravel::Result<T>` untuk error handling. Error domain di-derive `thiserror::Error` + `Status` dengan `#[status(409)]`. Di brief tertulis `LaravelResult`, tapi nama aslinya `laravel::Result`.
> - Typed columns seperti `FlashSaleItem::available_stock`. Ini yang di brief disebut "strict column tokens". Salah nama kolom atau salah tipe gagal saat compile.
> - Relasi model tidak pernah di-lazy-load diam-diam. Relasi harus dimuat eksplisit dengan `with`.
> - `db::transaction`, `db::query!` / `db::raw!` (binding aman), `lock_for_update().skip_locked()`, `upsert`.
> - Queue driver `database` + **Workflows** (durable, `run.sleep(..)` bertahan melewati restart worker). Job yang di-dispatch di dalam transaksi baru di-push setelah commit.
>
> Status beta berarti API bisa berubah. Karena itu semua jaminan anti-overselling tetap diletakkan di level SQL.

---

## 1. Overview & Tujuan

Flash sale menjual stok sangat terbatas (misalnya 100 unit) dengan harga diskon besar pada jam tertentu. Dalam beberapa detik pertama bisa masuk ribuan request checkout bersamaan.

**Tujuan utama**
1. **Nol overselling**: jumlah unit terjual + ter-reserve tidak pernah melebihi `total_stock`, berapa pun tingkat konkurensinya.
2. **Nol double-order dari double-submit**: klik ganda atau retry jaringan dengan `Idempotency-Key` yang sama selalu menghasilkan satu order yang sama.
3. **Stok tidak "nyangkut"**: order `PENDING` yang tidak dibayar dalam **5 menit** otomatis `EXPIRED`, dan stoknya kembali tepat **satu kali**.
4. **Terukur**: diverifikasi dengan k6 pada 2.000 request checkout bersamaan.

**Non-goals**: autentikasi asli (pakai header `X-User-Id` sebagai mock), integrasi payment gateway, cart multi-item, admin panel, dan multi-region.

---

## 2. Arsitektur & Stack

```
            ┌──────────── k6 (2.000 VU) ────────────┐
            ▼                                        │
   ┌──────────────────┐   1 statement atomik   ┌─────────────┐
   │  HTTP API         │ ─────────────────────▶ │ PostgreSQL  │
   │  (Laravel Rust)   │   + tx pendek          │  16         │
   └──────────────────┘                         │  - items    │
            │ enqueue (dalam tx yang sama)       │  - orders   │
            ▼                                    │  - jobs     │
   ┌──────────────────┐   UPDATE … SKIP LOCKED   │             │
   │  Restock Worker   │ ─────────────────────▶ │             │
   │ (durable job +    │                         └─────────────┘
   │  sweeper 30 dtk)  │
   └──────────────────┘
```

| Komponen | Pilihan | Alasan |
|---|---|---|
| Framework | Laravel Rust 0.1.x (Axum + Tokio + SQLx), dibuat lewat `laravel new --rust` | Sesuai brief. Validasi input dan kolom dicek saat compile time |
| Database | PostgreSQL 16 (driver default Laravel Rust, feature `database-postgres`) | `UPDATE … RETURNING`, partial unique index, `FOR UPDATE SKIP LOCKED`, `CHECK` constraint |
| Queue / workflow | Queue driver `database` + **Laravel Workflows** (`ExpireOrderWorkflow`) + scheduler sweeper | Workflow dimulai di dalam `db::transaction` (baru di-push setelah commit) dan tahan restart worker. Sweeper menutup celah kalau push gagal setelah commit. Tidak perlu Redis |
| Load test | k6 | Skenario `shared-iterations` / `per-vu-iterations`, threshold sebagai pass/fail |
| Runtime lokal | Docker Compose (app + postgres + worker) | Benchmark bisa diulang di mesin mana pun |

**Prasyarat:** Rust 1.100.1 ✅, k6 2.4.0 ✅, Node 24 ✅, dan Docker 29 ✅ sudah terpasang. Yang **belum** adalah Laravel CLI baru (`curl -fsSL https://laravel.com/install.sh | sh`). Laravel Installer lama via Composer (5.32) yang sekarang terpasang tidak mendukung `--rust`, dan `~/.laravel/bin` harus berada di depan path Composer dalam `PATH`. Ini dikerjakan di FLASH-01.

Catatan: `laravel new --rust` membuat starter dengan frontend Inertia/React. Project ini hanya memakai API JSON, jadi frontend dibiarkan default dan tidak dikembangkan.

---

## 3. Skema Database

Uang disimpan sebagai `BIGINT` dalam rupiah, tanpa float. Semua waktu disimpan dalam UTC. Kolom `timestamp` dari schema builder Laravel Rust di PostgreSQL menjadi `timestamp(6)` tanpa zona waktu, dan framework selalu menulis nilainya dalam UTC. Karena itu, perbandingan waktu di SQL wajib memakai `timezone('UTC', now())`, bukan `now()` mentah.

### 3.1 `flash_sale_items`

| Kolom | Tipe | Constraint |
|---|---|---|
| `id` | `BIGSERIAL` | PK |
| `sku` | `VARCHAR(64)` | `NOT NULL UNIQUE` |
| `name` | `VARCHAR(255)` | `NOT NULL` |
| `original_price` | `BIGINT` | `NOT NULL CHECK (original_price > 0)` |
| `flash_price` | `BIGINT` | `NOT NULL CHECK (flash_price > 0 AND flash_price <= original_price)` |
| `total_stock` | `INTEGER` | `NOT NULL CHECK (total_stock >= 0)` |
| `available_stock` | `INTEGER` | `NOT NULL CHECK (available_stock >= 0 AND available_stock <= total_stock)` |
| `max_qty_per_user` | `SMALLINT` | `NOT NULL DEFAULT 1 CHECK (max_qty_per_user BETWEEN 1 AND 10)` |
| `starts_at` | `TIMESTAMP` (UTC) | `NOT NULL` |
| `ends_at` | `TIMESTAMP` (UTC) | `NOT NULL`, `CHECK (ends_at > starts_at)` |
| `created_at` / `updated_at` | `TIMESTAMP` (UTC) | `NOT NULL DEFAULT now()` |

Index: `(starts_at, ends_at)` untuk listing sale yang aktif.

`CHECK (available_stock >= 0)` adalah **jaring pengaman terakhir**. Kalau ada bug di aplikasi, DB yang menolak, sehingga stok tidak bisa jadi negatif.

### 3.2 `flash_sale_orders`

| Kolom | Tipe | Constraint |
|---|---|---|
| `id` | `UUID` (v7, dibuat di app) | PK |
| `flash_sale_item_id` | `BIGINT` | `NOT NULL REFERENCES flash_sale_items(id)` |
| `user_id` | `BIGINT` | `NOT NULL` |
| `quantity` | `SMALLINT` | `NOT NULL CHECK (quantity > 0)` |
| `unit_price` | `BIGINT` | `NOT NULL` (snapshot `flash_price`) |
| `total_amount` | `BIGINT` | `NOT NULL CHECK (total_amount = unit_price * quantity)` |
| `status` | `VARCHAR(16)` | `NOT NULL CHECK (status IN ('PENDING','PAID','EXPIRED'))` |
| `idempotency_key` | `VARCHAR(64)` | `NOT NULL` |
| `request_hash` | `CHAR(64)` | `NOT NULL` (SHA-256 dari body yang dinormalisasi) |
| `payment_ref` | `VARCHAR(64)` | `NULL UNIQUE` |
| `expires_at` | `TIMESTAMP` (UTC) | `NOT NULL` (= `created_at + 5 menit`) |
| `paid_at` / `expired_at` | `TIMESTAMP` (UTC) | `NULL` |
| `created_at` / `updated_at` | `TIMESTAMP` (UTC) | `NOT NULL DEFAULT now()` |

**Unique constraint**
- `UNIQUE (user_id, idempotency_key)`: dasar idempotensi.
- `UNIQUE (user_id, flash_sale_item_id) WHERE status IN ('PENDING','PAID')` (partial unique index): satu user hanya boleh punya satu order aktif per item. Setelah order-nya `EXPIRED`, user boleh mencoba lagi.

**Index**: `(expires_at) WHERE status = 'PENDING'` untuk sweeper.

**Invariant sistem** (dicek di test dan setelah k6):
```
total_stock = available_stock + SUM(quantity WHERE status IN ('PENDING','PAID'))
```

### 3.3 Tabel queue & workflow (milik framework)
Tabel queue (`jobs`, `failed_jobs`, job batches) dibuat oleh migration bawaan lewat `queue::tables!`, dan tabel workflow dibuat lewat migration bawaan Workflows. Skemanya **tidak** didefinisikan sendiri. Kita hanya memakai API-nya.

---

## 4. Spesifikasi Endpoint

Semua endpoint wajib membawa `X-User-Id: <int>` (mock auth). Bentuk error seragam:
```json
{ "error": { "code": "SOLD_OUT", "message": "Stok flash sale habis" } }
```
Untuk error validasi (`422 VALIDATION_FAILED`), objek `error` menyertakan field tambahan `"details"` berisi map pesan error per field (misalnya `{ "per_page": ["..."] }`).

### 4.1 `GET /api/v1/flash-sales`
Menampilkan item flash sale yang aktif atau akan datang.

Query: `status=active|upcoming|all` (default `active`), `page` (≥1), `per_page` (1–100, default 20).

`200 OK`
```json
{
  "data": [{
    "id": 1, "sku": "FS-IPHONE-001", "name": "iPhone 17 128GB",
    "original_price": 18999000, "flash_price": 9999000,
    "total_stock": 100, "available_stock": 37, "max_qty_per_user": 1,
    "starts_at": "2026-12-12T12:00:00Z", "ends_at": "2026-12-12T13:00:00Z",
    "sale_status": "ACTIVE"
  }],
  "meta": { "page": 1, "per_page": 20, "total": 5 }
}
```
`available_stock` hanya informasi. Nilainya bisa sudah basi saat checkout, dan itu memang disengaja.

### 4.2 `POST /api/v1/flash-sales/checkout`
Header: `Idempotency-Key: <8–64 char, [A-Za-z0-9_-]>` (**wajib**)
Body: `{ "flash_sale_item_id": 1, "quantity": 1 }`

| Status | Code | Kondisi |
|---|---|---|
| `201 Created` | — | Order `PENDING` baru dibuat dan stok ter-reserve |
| `200 OK` + `Idempotent-Replayed: true` | — | Key yang sama dengan body yang sama, mengembalikan order yang sudah ada |
| `400` | `IDEMPOTENCY_KEY_MISSING` / `_INVALID` | Header tidak ada atau formatnya salah |
| `401` | `UNAUTHENTICATED` | `X-User-Id` tidak ada atau tidak valid |
| `404` | `ITEM_NOT_FOUND` | Item tidak ada |
| `409` | `SOLD_OUT` | Stok tidak cukup |
| `409` | `ALREADY_ORDERED` | User sudah punya order aktif untuk item ini |
| `409` | `SALE_NOT_ACTIVE` | Di luar `starts_at`–`ends_at` |
| `415` | `UNSUPPORTED_MEDIA_TYPE` | `Content-Type` bukan `application/json` |
| `422` | `VALIDATION_FAILED` | Body tidak valid, JSON rusak, atau `quantity > max_qty_per_user` |
| `422` | `IDEMPOTENCY_KEY_REUSED` | Key yang sama dipakai dengan body berbeda |
| `503` | `SERVICE_BUSY` | Pool koneksi DB penuh melewati `acquire_timeout` |

`201` body:
```json
{ "data": { "order_id": "0193…", "status": "PENDING", "quantity": 1,
  "total_amount": 9999000, "expires_at": "2026-12-12T12:05:00Z" } }
```

### 4.3 `POST /api/v1/flash-sales/orders/{order_id}/pay`
Body: `{ "payment_ref": "SIM-PAY-abc123" }` (simulasi hasil dari payment gateway)

| Status | Code | Kondisi |
|---|---|---|
| `200 OK` | — | `PENDING` berubah jadi `PAID`, atau order sudah `PAID` dengan `payment_ref` yang sama (idempoten) |
| `404` | `ORDER_NOT_FOUND` | Order tidak ada, **atau milik user lain** (supaya tidak membocorkan keberadaan order) |
| `409` | `ORDER_ALREADY_PAID` | Sudah `PAID` dengan `payment_ref` yang berbeda |
| `410 Gone` | `ORDER_EXPIRED` | Status `EXPIRED`, atau `expires_at` sudah lewat walaupun worker belum jalan |
| `422` | `VALIDATION_FAILED` | `order_id` bukan UUID, atau `payment_ref` tidak valid |
| `409` | `PAYMENT_REF_CONFLICT` | `payment_ref` sudah dipakai order lain |

---

## 5. Strategi Teknis

### 5.1 Atomic stock deduction (anti-overselling)
Tidak ada pola *read-then-write* (`SELECT stock` lalu `if stock > 0` lalu `UPDATE`), karena pola itu adalah sumber overselling. Pengurangan stok dilakukan dengan **satu statement kondisional**:

```sql
UPDATE flash_sale_items
   SET available_stock = available_stock - $qty, updated_at = now()
 WHERE id = $item_id
   AND available_stock >= $qty
   AND timezone('UTC', now()) BETWEEN starts_at AND ends_at
RETURNING flash_price, available_stock;
```
- PostgreSQL mengambil row lock. Request lain mengantri, lalu mengevaluasi ulang `WHERE` terhadap nilai terbaru (perilaku READ COMMITTED). Jadi tepat N request yang lolos untuk stok N.
- 0 row berarti stok habis atau sale tidak aktif. Penyebabnya dibedakan dengan query baca ringan **setelah** rollback, hanya untuk memilih kode error.
- `CHECK (available_stock >= 0)` jadi lapisan kedua.
- Transaksi harus **sependek mungkin** karena satu row item adalah *hot row*: tidak ada I/O eksternal di dalam tx.

### 5.2 Idempotency-Key (anti double-submit)
Alur checkout dalam **satu transaksi**:
1. Hitung `request_hash = sha256(canonical_json(body))`.
2. `INSERT INTO flash_sale_orders (…) VALUES (…) ON CONFLICT (user_id, idempotency_key) DO NOTHING RETURNING id`.
   - Request kedua dengan key yang sama akan **tertahan** di unique index sampai tx pertama selesai. Ini serialisasi alami, tanpa distributed lock.
   - Tidak ada row yang dikembalikan berarti key sudah ada. `SELECT` order tersebut: kalau hash sama, kembalikan `200` dengan `Idempotent-Replayed: true`. Kalau beda, kembalikan `422 IDEMPOTENCY_KEY_REUSED`.
3. Jalankan atomic deduction (5.1). Kalau 0 row, **ROLLBACK** sehingga row order ikut hilang. Retry dengan key yang sama akan dievaluasi ulang dan wajar mendapat `SOLD_OUT` lagi.
4. Pelanggaran partial unique `(user_id, item_id)` dikembalikan sebagai `409 ALREADY_ORDERED`.
5. Start `ExpireOrderWorkflow { order_id }` di dalam `db::transaction` yang sama, lalu COMMIT. Framework baru mem-push-nya setelah commit, dan membuangnya kalau terjadi rollback.

Urutan langkah 2 lalu 3 disengaja. Lock idempotensi diambil sebelum row stok, sehingga duplikat tidak sempat ikut mengantri di hot row.

### 5.3 Auto-release / restock (batas bayar 5 menit)
Dua mekanisme, keduanya memakai **transisi status kondisional yang sama**:

```sql
-- dalam 1 tx
UPDATE flash_sale_orders
   SET status='EXPIRED', expired_at=now(), updated_at=now()
 WHERE id = $id AND status='PENDING' AND expires_at <= now()
RETURNING flash_sale_item_id, quantity;
-- hanya jika 1 row:
UPDATE flash_sale_items SET available_stock = available_stock + $qty WHERE id = $item_id;
```
1. **Laravel Workflow `ExpireOrderWorkflow`** per order: `run.sleep(PAYMENT_TTL)` lalu step `"expire"` yang memanggil `ExpiryService::expire(order_id)`. Run di-start "once" dengan key `order_id`, sehingga tidak ada run dobel. Sleep-nya durable karena run disuspend dan dilanjutkan oleh queue worker walaupun worker di-restart atau ada deploy. Step yang gagal di-retry dengan backoff, dan kegagalan permanen tercatat sebagai run `failed` di `workflow_runs`.
2. **Sweeper** lewat Laravel scheduler tiap 30 detik sebagai jaring pengaman, misalnya kalau push workflow gagal setelah commit atau worker mati lama. Sweeper memproses batch order yang `PENDING` dan `expires_at <= now()` dengan `limit(500).lock_for_update().skip_locked()`.

**Exactly-once restock**: restock hanya terjadi kalau transisi `PENDING → EXPIRED` berhasil (1 row). Step workflow yang di-replay atau di-retry, sweeper yang bersamaan, semuanya menghasilkan 0 row, jadi tidak ada restock ganda. Ini juga memenuhi aturan Workflows bahwa step harus idempoten.

**Race antara bayar dan expire**: endpoint pay memakai `UPDATE … SET status='PAID' WHERE id=$id AND user_id=$uid AND status='PENDING' AND expires_at > now()`. Pay dan expire sama-sama bersyarat `status='PENDING'` pada row yang sama, jadi hanya satu yang bisa menang. Boundary-nya tegas: `expires_at > now()` untuk pay dan `<= now()` untuk expire.

---

## 6. Non-Functional Requirements

| Kategori | Target |
|---|---|
| Correctness | 0 overselling, 0 order dobel per Idempotency-Key, 0 restock ganda, invariant stok (3.2) selalu benar |
| Latensi checkout (lokal, Docker, 2.000 VU) | p95 < 500 ms, p99 < 1.000 ms |
| Error rate | 0 respons `5xx`. Semua penolakan harus `4xx` yang terdefinisi |
| Ketahanan | Worker bisa di-kill dan restart tanpa kehilangan expiry (sweeper akan menangkapnya) |
| Observability | Log terstruktur (JSON) dengan `order_id`, `user_id`, `idempotency_key`, `outcome`, dan latensi. Endpoint `/api/healthz` (cek DB) + `/up` bawaan framework |
| Konfigurasi | `PAYMENT_TTL_SECONDS` (default 300), `SWEEPER_INTERVAL_SECONDS` (default 30), dan ukuran pool DB lewat env |
| Kualitas kode | Tidak ada `unwrap()`/`expect()` di jalur request. Semua handler mengembalikan `laravel::Result`, dan error domain memakai `#[derive(thiserror::Error, Status)]` sehingga langsung menjadi respons JSON dengan status yang benar. Dengan `APP_DEBUG=false`, pesan internal tidak bocor |

### Target benchmark k6 (FLASH-06)
Skenario utama: 1 item dengan `total_stock = 100`, **2.000 VU** masing-masing melakukan 1 checkout secara bersamaan dengan `user_id` dan key unik.

| Metrik | Kriteria lulus |
|---|---|
| `201 Created` | **tepat 100** |
| `409 SOLD_OUT` | tepat 1.900 |
| `5xx` | 0 |
| `available_stock` akhir | 0 |
| Invariant SQL setelah test | benar (selisih = 0) |
| p95 `http_req_duration` | < 500 ms |

Skenario tambahan:
- **Double-submit**: 200 VU mengirim key yang sama 5× secara paralel. Hasilnya harus 200 order, bukan 1.000.
- **Expiry**: 100 order tidak dibayar. Setelah TTL (di-set 10 detik untuk test), `available_stock` kembali ke 100.

---

## 7. Risiko & Keputusan Terbuka

| # | Hal | Rekomendasi |
|---|---|---|
| 1 | Laravel Rust masih beta (0.1.x), dan stable direncanakan sekitar 6–8 minggu setelah rilis | Pin versi di `Cargo.lock`. Logika kritis diletakkan di SQL, dan kalau ada perilaku framework yang meragukan, ditulis langsung dengan `db::query!` |
| 2 | Hot row pada 1 item membatasi throughput | Cukup untuk target 2.000 VU. Sharding stok per bucket ditandai *out of scope* |
| 3 | PostgreSQL vs MySQL | PostgreSQL karena partial unique index dan `RETURNING`. MySQL akan butuh kolom generated untuk unique aktif |
