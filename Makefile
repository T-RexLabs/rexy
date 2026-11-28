.PHONY: help build tui doctor check macos-sandbox windows-sandbox

help:
	@printf '%s\n' 'Harness commands' \
		'  make build   Build Rexy and the harness CLI.' \
		'  make tui     Start Rexy with your configured model.' \
		'  make doctor  Check the local harness database.' \
		'  make macos-sandbox  Build the native macOS command runner.' \
		'  make windows-sandbox  Build the native Windows command runner.' \
		'  make check   Run formatting, lint, test, and documentation checks.'

build:
	cargo build --locked -p harness-cli -p rexy-server -p rexy-tui

tui: build
	cargo run --locked -p rexy-tui

doctor:
	cargo run --locked -p harness-cli -- doctor

check:
	./scripts/quality.sh

macos-sandbox:
	sh ./scripts/build-macos-sandbox.sh

windows-sandbox:
	powershell -NoProfile -File ./scripts/build-windows-sandbox.ps1
