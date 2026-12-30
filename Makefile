.PHONY: up up-app down migrate fresh test check bench

up:
	docker compose up -d --wait

up-app:
	docker compose --profile app up -d --build --wait

down:
	docker compose --profile app down

migrate:
	cargo run -- migrate --force

fresh:
	cargo run -- migrate:fresh --force

test:
	cargo test

check:
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings
	cargo test

bench:
	./loadtest/bench.sh
