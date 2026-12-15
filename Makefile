.PHONY: check rust python install links cn

BIN ?= /opt/homebrew/bin

check: rust python

rust:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo test --workspace

python:
	python3 -m py_compile host/rmppp-cn/rmppp_cn/*.py
	sh -n host/rmppp-cn/tools/fcprobe.sh
	host/rmppp-cn/rmppp-cn --help >/dev/null

install:
	cargo install --path host/rmppp

links:
	ln -sf "$(CURDIR)/host/rmppp-cn/rmppp-cn" "$(BIN)/rmppp-cn"
	-rm -f "$(BIN)/rmpp" "$(BIN)/rmpp-cn" "$(BIN)/rmpp-sh" "$(BIN)/rmpp-web"

cn:
	host/rmppp-cn/rmppp-cn install
