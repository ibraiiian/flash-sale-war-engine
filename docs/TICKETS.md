# TICKETS — Flash Sale War Barang & Auto-Restock Engine

Referensi: [`PRD.md`](./PRD.md). Tiket dikerjakan **berurutan**. Setiap tiket baru dianggap selesai kalau semua Acceptance Criteria sudah dicentang dan `cargo test` hijau.

**Konvensi umum (berlaku di semua tiket)**
- Semua handler mengembalikan `laravel::Result<T>` (di brief disebut `LaravelResult`). Error domain ditulis sebagai enum `FlashSaleError` dengan `#[derive(Debug, thiserror::Error, Status)]` dan `#[status(..)]` per variant, lalu dirender menjadi `{ "error": { "code", "message" } }`.
- Tidak ada `unwrap()`/`expect()`/`panic!` di jalur request. Lint `clippy::unwrap_used` dan `clippy::expect_used` di-`deny`.
- Tidak ada silent lazy-loading. Ini sudah dijamin framework, jadi relasi wajib dimuat lewat `with(..)` atau di-query eksplisit (`order.item()`).
- Kolom direferensikan lewat typed columns model (misalnya `FlashSaleItem::available_stock`), bukan string literal, supaya typo dan salah tipe tertangkap saat compile. `db::table("…")` + `col("…")` hanya dipakai kalau memang tidak ada model untuk tabel itu.
- Raw SQL hanya lewat `db::query!` / `db::raw!` dengan binding `{var}`. `AssertSqlSafe` dilarang.
- Mock auth: header `X-User-Id` di-extract oleh satu extractor/middleware `AuthUser`.

---

## FLASH-01 — Project Setup, Database Migrations & Model Definitions ✅ (selesai 2026-12-03)

**Summary**
Siapkan kerangka project Laravel Rust, infrastruktur lokal, skema DB (PRD §3), dan model yang type-safe.

**Technical Implementation Notes**
- Pasang Laravel CLI baru (`curl -fsSL https://laravel.com/install.sh | sh`). Pastikan `~/.laravel/bin` ada di depan path Composer dalam `PATH`, dan `laravel --version` menampilkan `Laravel CLI`. Installer Composer 5.32 yang lama tidak mendukung `--rust`.
- `laravel new flash-sale-war-engine --rust` di `~/project/`, dengan `docs/` yang sudah ada dipertahankan. Pin versi `laravel-rust` di `Cargo.lock`, dan buat `rust-toolchain.toml` (≥ 1.99).
- `docker-compose.yml`: `postgres:16` (dengan healthcheck). App dan worker dijalankan lewat `laravel serve` / `laravel queue:work` + scheduler. `.env.example` berisi `DB_CONNECTION=postgres`, `DATABASE_URL`, `QUEUE_CONNECTION=database`, `PAYMENT_TTL_SECONDS=300`, `SWEEPER_INTERVAL_SECONDS=30`, dan `APP_DEBUG=false` untuk benchmark.
- Migrations (urut, forward-only). Constraint yang tidak didukung schema builder (partial unique, `CHECK`) ditulis dengan `db::statement`/raw SQL di dalam migration:
  1. `create_flash_sale_items`: semua `CHECK` constraint di PRD §3.1.
  2. `create_flash_sale_orders`: FK, `CHECK status`, `CHECK total_amount`, `UNIQUE(user_id, idempotency_key)`, partial unique `uq_orders_active_user_item (user_id, flash_sale_item_id) WHERE status IN ('PENDING','PAID')`, dan partial index `(expires_at) WHERE status='PENDING'`.
  3. Migration bawaan queue (`queue::tables!`) + tabel Workflows. Bawaan framework, tidak dimodifikasi.
- Model `#[model]`: `FlashSaleItem`, `FlashSaleOrder`. `OrderStatus` adalah Rust `enum` (bukan `String`) yang dipetakan ke `VARCHAR`. Uang memakai newtype `Rupiah(i64)` (atau `i64` kalau custom type belum didukung, dicatat).
- Relasi `FlashSaleOrder` belongs-to `FlashSaleItem` dideklarasikan, dan hanya dimuat lewat `with`.
- `FlashSaleError` enum (`thiserror` + `Status`) dengan semua code dari PRD §4. Kalau format error JSON default framework berbeda dari `{error:{code,message}}`, sesuaikan lewat exception rendering di `errors.md`.
- Endpoint `GET /api/healthz` (cek koneksi DB). Framework juga punya `/up` bawaan, tapi `/up` tidak mengecek DB.
- CI lokal: `make check` menjalankan `cargo fmt --check && cargo clippy -- -D warnings && cargo test`.

**Acceptance Criteria**
- [x] `laravel --version` menampilkan `Laravel CLI`, dan project ter-generate dengan `--rust`.
- [x] `docker compose up -d` lalu `GET /api/healthz` mengembalikan `200 {"status":"ok","db":"ok"}`.
- [x] `migrate` berjalan dari database kosong, dan `migrate` kedua tidak menjalankan apa pun. Migration di Laravel Rust forward-only (tidak ada `down`/rollback), jadi rebuild lokal memakai `migrate:fresh`.
- [x] Test integrasi: `INSERT` item dengan `available_stock = -1` ditolak DB (check violation).
- [x] Test integrasi: `available_stock > total_stock` ditolak.
- [x] Test integrasi: dua order dengan `(user_id, idempotency_key)` yang sama, insert kedua ditolak unique violation.
- [x] Test integrasi: dua order `PENDING` untuk user + item yang sama ditolak. Kalau yang pertama `EXPIRED`, insert kedua **diterima**.
- [x] Mengakses relasi yang belum dimuat lewat `with` tidak memicu query tersembunyi (dibuktikan dengan test atau query log).
- [x] Typo nama kolom (misalnya `FlashSaleItem::available_stok`) dan membandingkan `available_stock` dengan string sama-sama gagal compile (`compile_fail` doctest).
- [x] `make check` hijau.

**Edge Cases**
- Port Postgres 5432 sudah dipakai di host, jadi port bisa dikonfigurasi lewat env.
- Migration dijalankan dua kali tidak boleh error (idempoten via tabel migrations).
- Timezone: kolom `timestamp` framework = `timestamp` tanpa zona di PostgreSQL, dan nilainya selalu UTC. SQL mentah memakai `timezone('UTC', now())`.
- `CHECK flash_price <= original_price` dan `ends_at > starts_at` ditolak pada data yang tidak valid.

---

## FLASH-02 — Seeder Data Flash Sale & Endpoint Listing Produk ✅ (selesai 2026-12-11)

**Summary**
Seeder data yang deterministik untuk dev dan benchmark, plus `GET /api/v1/flash-sales` (PRD §4.1).

**Technical Implementation Notes**
- Seeder `flash_sales` (`database/seeders/flash_sales.rs`, dipanggil dari default `database` seeder): 5 item dengan kombinasi aktif, akan datang, sudah lewat, stok 0, dan satu item khusus benchmark `FS-BENCH-001` (stok 100, aktif ±1 jam dari sekarang).
- Seeder idempoten: `UPSERT ON CONFLICT (sku)`, sekaligus me-reset stok dan menghapus order item tersebut dalam satu transaksi. Karena `Model::upsert` di `laravel-rust` 0.1.5 membatasi tuple kolom campuran hingga 6 kolom, upsert memakai `db::table(FlashSaleItem::META.table).upsert(...)` dengan nama kolom dari typed column tokens (`FlashSaleItem::*.name()`). Command: `laravel seed` (atau `laravel db:seed`) dan `laravel seed --reset-bench` (khusus mereset `FS-BENCH-001` sebelum setiap run k6).
- Mock auth: `HeaderUserGuard` (`RequestGuard`) di `src/http/guards.rs` mengekstrak `AuthUser` dari header `X-User-Id` (> 0) tanpa query DB, dipasang pada route group `/api/v1` lewat `Authenticate::via::<HeaderUserGuard>()`.
- Validasi query string: `#[laravel::query]` di `laravel-rust` 0.1.5 bersifat lenient untuk field ber-default (diam-diam jatuh ke default saat nilai invalid) dan mengembalikan `400` untuk field required. Agar memenuhi kontrak ketat `422 VALIDATION_FAILED`, parameter query diparsing ketat ke struct `#[laravel::input]` (`ListFlashSalesQuery`: `status: SaleFilter { Active, Upcoming, All }`, `page: u32 >= 1`, `per_page: u8` 1..=100) lalu divalidasi via `Validate::validate()` + `InvalidInput`, dan dirender di `src/app.rs` sebagai `{ "error": { "code": "VALIDATION_FAILED", "message", "details" } }`.
- `sale_status` dihitung di SQL (`CASE WHEN timezone('UTC', now()) < starts_at …`) supaya konsisten dengan clock DB (UTC), bukan clock app.
- Query listing memakai 1 query count + 1 query data. Tidak ada N+1.
- Response DTO terpisah dari model (`FlashSaleItemResource`), sehingga kolom internal (`created_at`, `updated_at`) tidak bocor.
- Urutan: `starts_at ASC, id ASC` (stabil untuk pagination).

**Acceptance Criteria**
- [x] `seed` dua kali berturut-turut tetap menghasilkan 5 item (tidak dobel).
- [x] `GET /api/v1/flash-sales` (default `active`) hanya mengembalikan item yang `now()` berada dalam window-nya.
- [x] `?status=upcoming` dan `?status=all` bekerja sesuai definisi.
- [x] `?per_page=0`, `?per_page=101`, `?page=0`, dan `?status=foo` menghasilkan `422 VALIDATION_FAILED` dengan detail field.
- [x] Response sesuai shape PRD §4.1 (`data[]`, `meta.page/per_page/total`), dan harga berupa integer.
- [x] Test memastikan jumlah query per request = 2 (dengan query counter/log).
- [x] Tanpa `X-User-Id` menghasilkan `401 UNAUTHENTICATED`.

**Edge Cases**
- Tidak ada item aktif menghasilkan `200` dengan `data: []` dan `total: 0`, bukan 404.
- `page` melebihi jumlah halaman menghasilkan `data: []`.
- Item dengan `available_stock = 0` tetap tampil dengan stok 0 (UI menampilkan "Habis").
- Batas window: tepat di `starts_at` dianggap aktif, dan tepat di `ends_at` dianggap aktif (inklusif, konsisten dengan `BETWEEN` di checkout).

---

## FLASH-03 — Validasi Input & Atomic Checkout Endpoint (Anti-Overselling + Idempotency-Key) ✅ (selesai 2026-12-18)

**Summary**
Inti sistem: `POST /api/v1/flash-sales/checkout` sesuai PRD §4.2, §5.1, dan §5.2.

**Technical Implementation Notes**
- `#[laravel::input] struct CheckoutInput { flash_sale_item_id: i64 (>=1), quantity: i16 (1..=10) }` dengan `#[validate(authenticated)]` dan `#[serde(deny_unknown_fields)]`. Middleware `require_json` memastikan `Content-Type` selain JSON menghasilkan `415 UNSUPPORTED_MEDIA_TYPE` dan JSON rusak dipetakan ke `422 VALIDATION_FAILED`. Handler juga menolak nilai string pada field integer (`"1"`) agar validasi JSON ketat. Validasi `quantity <= max_qty_per_user` dilakukan di `CheckoutService`.
- `IdempotencyKey` (`src/support/idempotency.rs`): wajib ada (`400 IDEMPOTENCY_KEY_MISSING`), panjang 8–64, karakter `[A-Za-z0-9_-]` (`400 IDEMPOTENCY_KEY_INVALID`).
- `request_hash` = SHA-256 hex (64 char) dari JSON kanonik dengan key terurut alfabetis (`{"flash_sale_item_id":...,"quantity":...}`), sehingga urutan key berbeda menghasilkan hash identik.
- `CheckoutService::checkout(user, key, input) -> laravel::Result<CheckoutOutcome>` dengan `enum CheckoutOutcome { Created(FlashSaleOrder), Replayed(FlashSaleOrder) }`. Handler `checkouts::store` memetakannya ke `201 Created` atau `200 OK` + header `Idempotent-Replayed: true`.
- Urutan di dalam **satu `db::transaction`** (READ COMMITTED): baca item tanpa lock beserta window, stok, dan ada tidaknya order user ini (untuk `404 ITEM_NOT_FOUND`, `max_qty_per_user`, dan menolak lebih awal dengan `SOLD_OUT` kalau stok sudah 0), replay order kalau `(user_id, idempotency_key)` sudah ada, lalu `INSERT … ON CONFLICT (user_id, idempotency_key) DO NOTHING RETURNING *`, lalu atomic `UPDATE flash_sale_items … WHERE id = … AND available_stock >= qty AND timezone('UTC', now()) BETWEEN starts_at AND ends_at RETURNING flash_price, available_stock`, lalu start `ExpireOrderWorkflow { order_id }` dengan `.unique(order_id)` (di-push setelah commit, dibuang saat rollback), lalu COMMIT. Kalau push itu gagal, order sudah ter-commit, jadi responsnya tetap `201` dan sweeper yang meng-expire order-nya.
- Untuk 0 row pada UPDATE: rollback, lalu baca ringan untuk menentukan kode error (`ITEM_NOT_FOUND`, `SALE_NOT_ACTIVE`, atau `SOLD_OUT`).
- Mapping error DB: unique violation pada index `flash_sale_orders_active_user_item_unique` mengecek dulu apakah `(user_id, idempotency_key)` sudah ter-commit (pengaman concurrent replay), dan jika tidak dikembalikan sebagai `FlashSaleError::AlreadyOrdered` (`#[status(409)]`). `sqlx::Error::PoolTimedOut` dirender sebagai `503 SERVICE_BUSY`. Error DB lain diteruskan dengan `?` menjadi `500`, dan `APP_DEBUG=false` memastikan pesan SQL tidak bocor.
- `expires_at = timezone('UTC', now()) + ({ttl_seconds} * interval '1 second')` dihitung di SQL dari `FlashSaleConfig` (`PAYMENT_TTL_SECONDS`, default 300). Pool DB default 50 (`DB_MAX_CONNECTIONS`) dengan `acquire_timeout(5s)`.
- `ExpireOrderWorkflow` didefinisikan di `src/workflows/expire_order.rs` (step `"expire"` masih placeholder hingga FLASH-05).

**Acceptance Criteria**
- [x] Checkout valid menghasilkan `201`, order `PENDING`, `available_stock` berkurang `quantity`, dan 1 run `ExpireOrderWorkflow` untuk order tersebut (diverifikasi dengan workflow fake di test).
- [x] Checkout yang gagal (sold out/rollback) **tidak** memulai workflow.
- [x] Request yang sama (key + body sama) diulang menghasilkan `200` + `Idempotent-Replayed: true` dengan `order_id` yang sama, dan stok tidak berkurang lagi.
- [x] Key sama tapi body beda menghasilkan `422 IDEMPOTENCY_KEY_REUSED`.
- [x] Tanpa header atau key tidak valid menghasilkan `400`.
- [x] Stok 0 menghasilkan `409 SOLD_OUT`, dan tidak ada row order yang tertinggal.
- [x] Sale belum mulai atau sudah selesai menghasilkan `409 SALE_NOT_ACTIVE`.
- [x] User yang sudah punya order aktif lalu checkout dengan key baru menghasilkan `409 ALREADY_ORDERED`.
- [x] `quantity > max_qty_per_user` menghasilkan `422`.
- [x] **Test konkurensi (Rust, tokio):** stok 10, 200 task paralel dengan user berbeda. Hasilnya tepat 10 `Created`, 190 `SOLD_OUT`, `available_stock = 0`, dan invariant PRD §3.2 benar. Diulang 20× tanpa flaky.
- [x] **Test konkurensi idempotensi:** 50 task paralel dengan user + key yang sama. Hasilnya tepat 1 order di DB dan semua response memiliki `order_id` yang sama.
- [x] Respons `500` tidak pernah membocorkan pesan SQL.

**Edge Cases**
- `quantity` negatif, 0, string, float, atau melebihi `i16` menghasilkan `422`, bukan panic.
- `flash_sale_item_id` tidak ada menghasilkan `404`, bukan `409`.
- Stok tersisa 1 dan request `quantity = 2` menghasilkan `SOLD_OUT` (stok 1 tetap ada untuk orang lain).
- Retry dengan key yang sama setelah sebelumnya `SOLD_OUT` dievaluasi ulang (tidak di-cache sebagai gagal).
- Retry dengan key yang sama setelah order-nya `EXPIRED` mengembalikan order `EXPIRED` yang lama (replay). Untuk mencoba lagi, user harus memakai key baru.
- Body kosong atau JSON rusak menghasilkan `422`. `Content-Type` selain JSON menghasilkan `415`.
- Dua request paralel dengan key sama dan body berbeda: satu menang, yang lain mendapat `422 IDEMPOTENCY_KEY_REUSED`.

---

## FLASH-04 — Payment Confirmation Endpoint & Validasi Status Order ✅ (selesai 2026-12-19)

**Summary**
`POST /api/v1/flash-sales/orders/{order_id}/pay` sesuai PRD §4.3, dengan transisi status yang aman terhadap race dengan expiry.

**Technical Implementation Notes**
- Path param `order_id` diterima sebagai `Params<String>` lalu diparsing ke `Uuid` di `order_payments::store` sebelum menyentuh DB. Karena `Params<Uuid>` bawaan `laravel-rust` merespons `404` saat gagal parse, parsing eksplisit ini memastikan format UUID salah menghasilkan `422 VALIDATION_FAILED` pada field `order_id` dengan 0 query DB.
- `#[laravel::input]` `#[validate(authenticated)]` `#[serde(deny_unknown_fields)]` `struct PayInput { #[validate(required, min_length(8), max_length(64), ascii, alpha_dash)] payment_ref: String }` + middleware `require_json` (`415` untuk non-JSON, `422` untuk JSON rusak).
- State machine eksplisit: `OrderStatus::can_transition_to(&self, next) -> bool` (hanya `PENDING → PAID` dan `PENDING → EXPIRED` yang legal), tercakup unit test 9 kombinasi di `tests/flash_sale_schema.rs`.
- Satu statement kondisional:
  `UPDATE flash_sale_orders SET status='PAID', paid_at=timezone('UTC', now()), updated_at=timezone('UTC', now()), payment_ref=$ref WHERE id=$id AND user_id=$uid AND status='PENDING' AND expires_at > timezone('UTC', now()) RETURNING *`.
- Kalau 0 row, `SELECT` order (filter `id` + `user_id`) untuk menentukan hasil: tidak ada atau bukan milik user menghasilkan `404 ORDER_NOT_FOUND`; `PAID` dengan `payment_ref` sama menghasilkan `200` (idempoten); `PAID` dengan `payment_ref` beda menghasilkan `409 ORDER_ALREADY_PAID`; `EXPIRED`, atau `PENDING` yang `expires_at <= timezone('UTC', now())`, menghasilkan `410 ORDER_EXPIRED` tanpa mengubah status di DB.
- Pay **tidak** menyentuh stok. Stok sudah di-reserve saat checkout dan sekarang dianggap terjual.
- Unique violation pada `payment_ref` menghasilkan `409 PAYMENT_REF_CONFLICT`.
- `ExpiryService::expire(order_id)` (`src/services/expiry.rs`) sudah disiapkan lebih awal untuk menjalankan test race `pay` vs `expire` 100× secara nyata, dan akan digunakan langsung oleh workflow & sweeper di FLASH-05.

**Acceptance Criteria**
- [x] Order `PENDING` yang belum expired lalu dibayar menghasilkan `200`, status `PAID`, dan `paid_at` terisi.
- [x] Pay diulang dengan `payment_ref` yang sama menghasilkan `200` dan data yang sama (idempoten).
- [x] Pay diulang dengan `payment_ref` beda menghasilkan `409 ORDER_ALREADY_PAID`.
- [x] Order milik user lain menghasilkan `404` (bukan 403).
- [x] `order_id` bukan UUID menghasilkan `422`.
- [x] Order `EXPIRED` menghasilkan `410 ORDER_EXPIRED`.
- [x] Order `PENDING` dengan `expires_at` lewat (worker belum jalan) menghasilkan `410`, dan status di DB **tidak** diubah jadi `PAID`.
- [x] **Test race:** order dengan `expires_at ≈ now()`, pay dan expire dijalankan paralel 100×. Di setiap percobaan hanya satu yang menang, dan tidak pernah terjadi `PAID` **dan** restock sekaligus.
- [x] Unit test state machine mencakup semua 9 kombinasi transisi.

**Edge Cases**
- Dua request pay paralel dengan ref yang sama: satu `200` (update), satu `200` (idempotent replay).
- Dua request pay paralel dengan ref berbeda: satu `200`, satu `409`.
- `payment_ref` yang sama dipakai untuk dua order berbeda menghasilkan `409 PAYMENT_REF_CONFLICT` pada order kedua.
- Clock skew app vs DB: semua perbandingan waktu dilakukan memakai `now()` milik DB.

---

## FLASH-05 — Auto-Restock Worker / Durable Workflow (Batas Bayar 5 Menit) ✅ (selesai 2026-12-30)

**Summary**
Laravel Workflow + sweeper yang meng-expire order `PENDING` lewat TTL dan mengembalikan stok **tepat sekali** (PRD §5.3).

**Technical Implementation Notes**
- **`ExpireOrderWorkflow { order_id: Uuid }`** (simpan ID, bukan model, sesuai rekomendasi dokumentasi Workflows). `handle`: `run.sleep(PAYMENT_TTL).await?` lalu step `"expire"` yang memanggil `ExpiryService::expire(order_id)`. Run di-start "once" dengan key `order_id`.
- Aturan `handle`: tidak ada side effect di luar step, dan tidak ada branching terhadap kolom yang bisa berubah di luar step (karena handle di-replay dari atas setiap advance).
- Retry step: `tries(5)` dengan backoff `[10s, 30s, 1m]`. Kegagalan permanen di-log sebagai error lewat hook `failed`. Di `laravel-rust` 0.1.5 run workflow yang gagal permanen **tidak** masuk `failed_jobs`: worker menghapus job-nya, dan run-nya tersimpan dengan status `failed` di `workflow_runs`. Lihat dengan `workflow:list --status=failed` dan ulangi dengan `workflow:retry {id}`.
- **`ExpiryService::expire(order_id) -> laravel::Result<ExpireOutcome>`**, dengan `enum ExpireOutcome { Expired { restocked: i16 }, Skipped(OrderStatus), NotFound }`. Isinya 1 `db::transaction`: conditional `UPDATE … status='EXPIRED' … WHERE status='PENDING' AND expires_at <= now() RETURNING`, lalu restock kalau ada 1 row.
- Kalau step berjalan sebelum `expires_at` (karena clock app dan DB berbeda), hasilnya `Skipped(Pending)` dan step mengembalikan `workflow::retry_after(sisa_waktu)`. Sisa waktu dihitung dengan clock DB.
- **Sweeper:** command `orders:expire-stale` yang dijadwalkan lewat Laravel scheduler tiap `SWEEPER_INTERVAL_SECONDS`. Command ini memilih order dengan `FlashSaleOrder::query()…limit(500).lock_for_update().skip_locked()` dan memanggil `ExpiryService` yang sama (tidak boleh ada logika duplikat). Lock hanya dipegang selama batch dipilih, lalu setiap order di-expire dalam transaksinya sendiri, supaya *hot row* item tidak terkunci selama 500 restock dan satu order yang bermasalah tidak menghentikan sweep.
- Scheduler hanya mendukung interval 1, 2, 5, 10, 15, 20, 30, dan 60 detik. Nilai `SWEEPER_INTERVAL_SECONDS` lain dibulatkan ke bawah ke interval terdekat (di atas 60 menjadi 60). Sweep yang tumpang tindih aman, jadi `without_overlapping` sengaja tidak dipakai: lock yang tertinggal dari proses yang mati justru akan menghentikan sweeper.
- `workflow:recover` (tiap 5 menit, karena tiap panggilan menambah satu job untuk setiap run yang terlambat) membangunkan run yang job-nya hilang, dan `workflow:prune` (harian) membersihkan run lama.
- Proses yang berjalan: `queue:work` (2 instance) + `schedule:work` di compose, lewat profile `app` (`make up-app`).
- Log per order: `order_id`, `outcome`, `restocked`, dan latensi dari `expires_at` sampai diproses (`overdue_ms`).

**Acceptance Criteria**
- [x] Dengan `PAYMENT_TTL_SECONDS=5`: checkout, tunggu ±7 detik, maka status `EXPIRED`, `expired_at` terisi, dan stok kembali.
- [x] Order yang sudah `PAID` sebelum TTL tidak berubah apa pun saat workflow-nya berjalan (`Skipped(Paid)`).
- [x] `ExpiryService::expire` dipanggil 2× untuk order yang sama hanya me-restock 1×.
- [x] Start workflow 2× untuk `order_id` yang sama hanya menghasilkan 1 run ("once").
- [x] Workflow + sweeper + 2 worker berjalan bersamaan pada 500 order expired. Totalnya tepat 500 restock, dan invariant PRD §3.2 benar.
- [x] Workflow dimatikan (atau run di-cancel lewat `workflow:` command), lalu sweeper tetap meng-expire order dalam ≤ 1 interval.
- [x] Kill worker di tengah sleep atau step lalu restart: run berlanjut, tidak ada order `PENDING` lewat TTL yang tertinggal, dan tidak ada restock ganda.
- [x] Step yang selalu gagal berhenti setelah `tries` habis, tercatat sebagai run `failed` (pengganti `failed_jobs`, lihat catatan di atas), dan tidak di-loop selamanya.
- [x] Test workflow memakai fasilitas testing Workflows (menjalankan run di test, melewati sleep tanpa menunggu 5 menit).
- [x] Setelah expire, user yang sama bisa checkout ulang item tersebut (partial unique index membolehkan).

**Edge Cases**
- Item sudah melewati `ends_at` saat restock: stok tetap dikembalikan (data tetap konsisten), walaupun tidak bisa dibeli lagi.
- Restock tidak boleh membuat `available_stock > total_stock`. CHECK constraint menolak, dan error itu harus di-log sebagai bug, bukan ditelan diam-diam.
- Order dihapus manual atau tidak ditemukan: job dianggap sukses (`NotFound`) dan dihapus.
- DB down sementara: worker melakukan retry koneksi dengan backoff, tidak crash-loop.

---

## FLASH-06 — K6 Load Testing Script & Dokumentasi README Benchmark ✅ (selesai 2026-12-30, kecuali target p95)

**Summary**
Membuktikan klaim PRD §6 dengan k6, lalu mendokumentasikan cara menjalankan dan hasilnya.

**Technical Implementation Notes**
- Pasang k6 (`brew install k6`). Script ada di `loadtest/`:
  - `checkout_war.js`: executor `per-vu-iterations`, 2.000 VU × 1 iterasi, `X-User-Id = __VU`, key `uuid` unik. Item `FS-BENCH-001` (stok 100). Stok direset oleh `loadtest/bench.sh` lewat `seed --reset-bench`, karena k6 tidak bisa menjalankan command dan endpoint reset publik terlalu berisiko. `setup()` mengecek stok awal dan menghentikan run kalau tidak sesuai.
  - `double_submit.js`: 200 user × 5 request paralel (`http.batch`) dengan key yang sama. Skenario ini butuh 200 order, jadi item bench direset dengan `--bench-stock=200`.
  - `expiry.js`: 100 checkout tanpa bayar, lalu menunggu TTL test (10 detik) + interval sweeper, kemudian assert stok kembali 100 lewat `GET /flash-sales`.
- Custom metrics dengan `Counter`: `checkout_created`, `checkout_sold_out`, `checkout_replayed`, `checkout_503`, `checkout_5xx`, `checkout_unexpected`.
- Supaya latensinya turun: checkout membaca stok dan order pembeli sekaligus, sehingga pembeli yang kehabisan ditolak tanpa `INSERT`. Queue dan workflow memakai pool koneksi `background` sendiri, sehingga pemenang tidak mengantri di belakang pembeli yang kalah.
- Thresholds (gagal berarti exit code ≠ 0):
  `checkout_created: ['count==100']`, `checkout_5xx: ['count==0']`, `http_req_duration{name:checkout}: ['p(95)<500','p(99)<1000']`.
- `loadtest/verify_invariant.sql`: query invariant PRD §3.2 + cek duplikasi `(user_id, idempotency_key)`. Dijalankan otomatis oleh `make bench` setelah k6.
- `make bench` menjalankan: build release, `compose up`, seed reset, k6 ketiga skenario, lalu verify SQL.
- `README.md`: arsitektur singkat, cara run, penjelasan strategi anti-overselling (link ke PRD), dan tabel hasil benchmark (spesifikasi mesin, p50/p95/p99, RPS, dan hitungan status code). Disertakan juga bagian "Bagaimana kalau pakai read-then-write?" yang menampilkan hasil run pada branch eksperimen naive sebagai pembanding overselling (opsional tapi direkomendasikan).

**Acceptance Criteria**
- [x] `make bench` berjalan end-to-end dari state bersih tanpa langkah manual (diuji dengan `BENCH_COMPOSE=0`; jalur Docker Compose untuk PostgreSQL-nya belum dijalankan).
- [x] `checkout_war.js`: tepat 100 `201`, 1.900 `409 SOLD_OUT`, dan 0 `5xx`.
- [ ] `checkout_war.js`: semua threshold hijau. Di VM 4 vCPU, p95 390–579 ms, jadi target < 500 ms belum stabil (`double_submit` juga pernah 513 ms). Dilanjutkan di FLASH-07.
- [x] `verify_invariant.sql`: selisih = 0 dan `available_stock = 0`.
- [x] `double_submit.js`: tepat 200 order di DB.
- [x] `expiry.js`: `available_stock` kembali 100 dalam ≤ TTL + 1 interval sweeper.
- [x] Run 3× berturut-turut dengan hasil correctness identik (latensi boleh bervariasi).
- [x] README berisi tabel hasil nyata (bukan placeholder) beserta spesifikasi mesin.

**Edge Cases**
- Batas file descriptor di macOS untuk 2.000 koneksi: dokumentasikan `ulimit -n 10240`.
- Pool DB lebih kecil dari konkurensi: request harus mengantri atau mendapat `503`, bukan `5xx` acak. `503` dihitung terpisah dan target-nya 0 dengan konfigurasi default.
- k6 dan app di mesin yang sama saling berebut CPU: catat hal ini di README sebagai keterbatasan benchmark.
- State sisa dari run sebelumnya: `bench.sh` me-reset sebelum tiap skenario, dan script gagal cepat kalau stok awal tidak sesuai.

---

## FLASH-07 — Stabilkan Latensi Checkout di Bawah 500 ms (p95)

**Summary**
Target PRD §6 (p95 checkout < 500 ms dengan 2.000 VU) belum tercapai secara stabil di FLASH-06. Tiket ini mencari penyebabnya dengan pengukuran, lalu membuatnya stabil tanpa mengubah jaminan stok dan idempotensi.

**Hasil Ukur Sejauh Ini** (30 Desember 2026, VM 4 vCPU, k6, API, worker, dan PostgreSQL di mesin yang sama)

| Pengukuran | p95 |
|---|---|
| `checkout_war` sebelum optimasi FLASH-06, 8 run | 751–955 ms, median 818 ms |
| `checkout_war` sesudah optimasi FLASH-06, 8 run | 392–728 ms, median 629 ms |
| `checkout_war`, 3 run di README | 390, 488, dan 579 ms |
| `double_submit`, 3 run di README | 260, 395, dan 513 ms |

p99 di ketiga run README selalu di bawah 1.000 ms, dan jumlah order selalu benar.

**Technical Implementation Notes**
- Penyebabnya **belum terbukti**. Mesin yang kecil baru dugaan: dalam pengukuran terpisah, k6 memakai sekitar 2,4 dari 4,1 detik CPU. Mulai dengan menjalankan `make bench` di laptop dan mencatat spesifikasinya.
- Yang sudah dicoba dan tidak menolong:
  - Ukuran pool DB 8 sampai 50: tidak ada pola yang konsisten.
  - Membuka koneksi pool lebih dulu sebelum rush: tidak ada perbaikan yang terlihat.
  - Cek stok di luar transaksi: lebih lambat (904–1.080 ms), karena semua pembeli lolos cek itu sebelum ada pemenang yang commit, lalu mengantri lagi.
- Yang belum dicoba:
  - Menjalankan k6 di mesin terpisah lewat `BASE_URL`, untuk memisahkan biaya load generator dari biaya aplikasi.
  - Mengukur pembagian waktu per request: antri pool, menunggu row item, query, dan commit.
  - Mengurangi kerja worker selama rush. Setiap order yang menang langsung menjalankan advance pertama workflow-nya, bersamaan dengan checkout yang lain.
- Threshold di `loadtest/*.js` tidak boleh dilonggarkan untuk meloloskan tiket ini.

**Acceptance Criteria**
- [ ] `make bench` di laptop (bukan VM 4 vCPU) dicatat: spesifikasi mesin serta p50/p95/p99 dari 5 run.
- [ ] Penyebab latensi ditunjukkan dengan angka, bukan dugaan.
- [ ] `checkout_war.js` dan `double_submit.js`: p95 < 500 ms dan p99 < 1.000 ms di 5 run berturut-turut pada mesin acuan yang ditulis di README.
- [ ] Correctness tidak berubah: tepat 100 `201`, 1.900 `409 SOLD_OUT`, 0 `5xx`, dan selisih invariant 0 di setiap run.
- [ ] `make check` hijau, termasuk semua test konkurensi.
- [ ] Tabel benchmark di README diperbarui, dan AC threshold di FLASH-06 dicentang.

**Edge Cases**
- Kalau target sudah stabil di laptop tanpa perubahan kode, tiket cukup ditutup dengan hasil ukurnya dan spesifikasi minimum mesin di README.
- Pembeli yang ditolak lebih cepat tetap harus mendapat kode error yang sama seperti sekarang (`SALE_NOT_ACTIVE`, `ALREADY_ORDERED`, atau replay didahulukan dari `SOLD_OUT`).
- Hasil antar-run bervariasi di mesin yang sibuk, jadi satu run yang hijau tidak cukup sebagai bukti.
