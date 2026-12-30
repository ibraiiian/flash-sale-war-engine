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
| FLASH-06 | k6 load test & benchmark | ✅ kecuali target p95, lihat [Benchmark](#benchmark) |
| FLASH-07 | Stabilkan p95 checkout < 500 ms | ⏳ |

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

Test memakai PostgreSQL dari `.env`. Kebanyakan test mendapat salinan database terisolasi dan di-rollback otomatis. Test `*_concurrency` dan `flash_sale_workers` memang harus commit, jadi mereka memakai database itu langsung dan membersihkan datanya sendiri, termasuk sisa run sebelumnya yang gagal. `flash_sale_workers` juga menjalankan sweeper, sehingga order `PENDING` yang sudah lewat waktu di database development ikut menjadi `EXPIRED`.

## Cara kerjanya

```
pembeli ──▶ API ──▶ 1 transaksi: INSERT order + UPDATE stok bersyarat ──▶ PostgreSQL
                          │ setelah commit                                   ▲
                          ▼                                                  │
                    ExpireOrderWorkflow (tidur 5 menit) ──▶ queue worker ────┤ expire + restock,
                    orders:expire-stale (tiap 30 detik) ──▶ scheduler ───────┘ tepat sekali
```

- **Tidak oversold:** stok hanya berkurang lewat satu `UPDATE … WHERE available_stock >= qty`. PostgreSQL mengantrikan pembeli di row itu dan mengecek ulang syaratnya untuk tiap orang. Pembacaan stok sebelumnya hanya boleh menolak pembeli, tidak pernah memberi barang.
- **Tidak dobel:** `Idempotency-Key` dikunci oleh unique index sebelum stok disentuh, jadi klik ganda mendapat order yang sama.
- **Stok kembali tepat sekali:** workflow dan sweeper memakai transisi `PENDING → EXPIRED` yang sama. Siapa pun yang kalah mendapat 0 row dan tidak menambah stok.

Alasan lengkapnya ada di [PRD §5](docs/PRD.md#5-strategi-teknis).

## Jaminan di level database

- `CHECK (available_stock >= 0 AND available_stock <= total_stock)`: stok tidak bisa negatif walaupun ada bug di aplikasi.
- `UNIQUE (user_id, idempotency_key)`: dasar idempotensi checkout.
- Partial unique `(user_id, flash_sale_item_id) WHERE status IN ('PENDING','PAID')`: satu order aktif per user per item.
- `CHECK (total_amount = unit_price * quantity)` dan `CHECK status IN (...)`.

## Benchmark

```sh
brew install k6     # atau lihat https://grafana.com/docs/k6/latest/set-up/install-k6/
ulimit -n 10240     # batas bawaan macOS terlalu kecil untuk 2.000 koneksi
make bench          # BENCH_RUNS=3 make bench untuk mengulang
```

`make bench` mem-build release, menyalakan PostgreSQL, API, 2 worker, dan scheduler, lalu menjalankan tiga skenario k6. Setelah tiap skenario, [`verify_invariant.sql`](loadtest/verify_invariant.sql) mengecek stok dan order langsung di database. Stok direset oleh `seed --reset-bench` sebelum tiap skenario, dan k6 berhenti kalau stok awalnya tidak sesuai. Semuanya jalan di database sendiri, `flash_sale_bench`, yang dibuat ulang tiap kali, jadi data development tidak tersentuh. Tanpa Docker, pakai `BENCH_COMPOSE=0` dan `BENCH_DATABASE_SERVER`.

Hasil 30 Desember 2026, 3 kali berturut-turut, di VM Linux 4 vCPU (Intel Xeon 2,6 GHz) dengan RAM 15 GB, PostgreSQL 16.16, dan k6 2.4.0:

| Skenario | Status code | `available_stock` akhir | p50 | p95 | p99 | RPS |
|---|---|---|---|---|---|---|
| **checkout_war:** 2.000 pembeli, stok 100 | 100 × `201`, 1.900 × `409 SOLD_OUT` | 0 | 233–378 ms | 390–579 ms | 475–743 ms | 1.675–2.153 |
| **double_submit:** 200 pembeli × 5 klik, stok 200 | 200 × `201`, 800 × `200` replay | 0 | 179–347 ms | 260–513 ms | 282–560 ms | 846–1.730 |
| **expiry:** 100 order tidak dibayar, TTL 10 detik | 100 × `201` | 100, kembali dalam 11,1–11,4 detik | | | | |

Di semua run: `5xx` = 0, `503` = 0, selisih invariant = 0, dan tidak ada `Idempotency-Key` dobel.

**Target p95 < 500 ms belum stabil di mesin ini.** Dari 3 run, `checkout_war` meleset sekali (579 ms) dan `double_submit` sekali (513 ms), jadi `make bench` keluar dengan error untuk threshold itu. k6, API, worker, dan PostgreSQL berebut 4 vCPU yang sama. Dalam pengukuran terpisah, k6 (termasuk persiapan 2.000 VU) memakai sekitar 2,4 dari 4,1 detik CPU. Untuk angka yang lebih adil, jalankan API dengan `SERVER_HOST=0.0.0.0`, lalu `k6 run -e BASE_URL=http://<ip>:8000 loadtest/checkout_war.js` dari mesin lain.

### Bagaimana kalau pakai read-then-write?

Branch [`experiment/naive-checkout`](../../tree/experiment/naive-checkout) membaca stok, memutuskan di aplikasi, lalu menulis hasilnya. Dengan `checkout_war` yang sama:

| | Order untuk 100 stok | `503` | Selisih invariant |
|---|---|---|---|
| `UPDATE` bersyarat (`main`) | **100** | 0 | 0 |
| Read-then-write | **1.364** | 636 | −1.296 |

`CHECK (available_stock >= 0)` tidak menolongnya, karena tiap transaksi menulis angka yang terlihat valid.

## Lisensi

MIT
