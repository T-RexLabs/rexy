.PHONY: help build install uninstall tui tui-smoke doctor check macos-sandbox windows-sandbox

export CARGO_TARGET_DIR ?= $(or $(CARGO_BUILD_TARGET_DIR),target)
target_subdir = $(if $(CARGO_BUILD_TARGET),/$(patsubst %.json,%,$(notdir $(CARGO_BUILD_TARGET))))
export REXY_BUILD_BIN_DIR = $(CARGO_TARGET_DIR)$(target_subdir)/debug
exe_suffix = $(if $(filter Windows_NT,$(OS)),.exe)
PREFIX ?= $(HOME)/.local
BINDIR ?= $(PREFIX)/bin
export REXY_INSTALL_BIN_DIR = $(DESTDIR)$(BINDIR)

help:
	@printf '%s\n' 'Harness commands' \
		'  make build   Build Rexy and the harness CLI.' \
		'  make install   Install Rexy and its server to ~/.local/bin by default.' \
		'  make uninstall Remove Rexy and its server from the install directory.' \
		'  make tui     Open Rexy or set up a provider.' \
		'  make tui-smoke  Try Rexy in a temporary offline workspace.' \
		'  make doctor  Check the local harness database.' \
		'  make macos-sandbox  Build the native macOS command runner.' \
		'  make windows-sandbox  Build the native Windows command runner.' \
		'  make check   Run formatting, lint, test, and documentation checks.'

build:
	cargo build --locked -p harness-cli -p rexy-server -p rexy-tui

install: build
	install -d -- "$$REXY_INSTALL_BIN_DIR"
	install -m 755 -- "$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)" \
		"$$REXY_BUILD_BIN_DIR/rexy-server$(exe_suffix)" "$$REXY_INSTALL_BIN_DIR"

uninstall:
	@test -n "$$REXY_INSTALL_BIN_DIR" || { printf '%s\n' 'Set BINDIR to the install directory.' >&2; exit 1; }
	rm -f -- "$$REXY_INSTALL_BIN_DIR/rexy$(exe_suffix)" "$$REXY_INSTALL_BIN_DIR/rexy-server$(exe_suffix)"

tui: build
	"$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)"

tui-smoke: build
	@set -eu; \
	if ! [ -t 0 ] || ! [ -t 1 ]; then \
		printf '%s\n' 'Run make tui-smoke in an interactive terminal.' >&2; \
		exit 1; \
	fi; \
	fixture=$$(mktemp -d "$${TMPDIR:-/tmp}/rexy-tui.XXXXXXXX"); \
	trap 'rm -rf -- "$$fixture"' EXIT; \
	trap 'exit 129' HUP; \
	trap 'exit 130' INT; \
	trap 'exit 143' TERM; \
	mkdir "$$fixture/project"; \
	printf '%s\n' 'before' > "$$fixture/project/sample.txt"; \
	printf '%s\n' 'Try hello or :read sample.txt. Press Ctrl+Q to quit.'; \
	TMPDIR="$$fixture" "$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)" --offline --offline-delay-ms 1200 \
		--workspace "$$fixture/project" --state-dir "$$fixture/state" --session smoke

doctor: build
	"$$REXY_BUILD_BIN_DIR/harness-cli$(exe_suffix)" doctor

check:
	./scripts/quality.sh

macos-sandbox:
	sh ./scripts/build-macos-sandbox.sh

windows-sandbox:
	powershell -NoProfile -File ./scripts/build-windows-sandbox.ps1
