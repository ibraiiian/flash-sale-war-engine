.PHONY: up down migrate fresh test check

up:
	docker compose up -d --wait

down:
	docker compose down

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
