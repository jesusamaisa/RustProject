.PHONY: check test run run-tiny bench up

check:            ## CI ile aynı denetimler
	cargo fmt --all --check
	cargo clippy --workspace --all-targets --locked -- -D warnings
	cargo clippy -p llm-edge --no-default-features --all-targets --locked -- -D warnings
	cargo test --workspace --locked

test:
	cargo test --workspace --locked

run:              ## mock motoru
	cargo run --release -p llm-edge -- serve

tiny.gguf:
	cargo run --release -p llm-edge -- make-tiny $@

run-tiny: tiny.gguf  ## gerçek candle yolu, rastgele ağırlıklar
	cargo run --release -p llm-edge -- serve --engine gguf --model $<

bench:            ## çalışan servise yük uygular
	cargo run --release -p edge-loadgen -- --concurrency 1,2,4,8 --requests 64

up:
	docker compose up --build
