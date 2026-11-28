.PHONY: help build doctor check

help:
	@printf '%s\n' 'Harness commands' \
		'  make build   Build the local CLI.' \
		'  make doctor  Check the local harness database.' \
		'  make check   Run formatting, lint, test, and documentation checks.'

build:
	cargo build --locked -p harness-cli

doctor:
	cargo run --locked -p harness-cli -- doctor

check:
	./scripts/quality.sh
