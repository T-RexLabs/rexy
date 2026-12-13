.PHONY: help build install uninstall tui tui-smoke tui-recovery tui-daily tui-native-acceptance tui-training tui-research tui-stream-scroll tui-native-prefix tui-routing platform-build platform-dev platform-demo platform-doctor doctor check macos-sandbox macos-dev-sandbox windows-sandbox

export CARGO_TARGET_DIR ?= $(or $(CARGO_BUILD_TARGET_DIR),target)
target_subdir = $(if $(CARGO_BUILD_TARGET),/$(patsubst %.json,%,$(notdir $(CARGO_BUILD_TARGET))))
export REXY_BUILD_BIN_DIR = $(CARGO_TARGET_DIR)$(target_subdir)/debug
export REXY_COMPACT_BIN_DIR = $(CARGO_TARGET_DIR)$(target_subdir)/compact
export MACOS_SANDBOX ?= none
exe_suffix = $(if $(filter Windows_NT,$(OS)),.exe)
PREFIX ?= $(HOME)/.local
BINDIR ?= $(PREFIX)/bin
export REXY_INSTALL_BIN_DIR = $(DESTDIR)$(BINDIR)

.PHONY: storage clean-cache package-tui

help:
	@printf '%s\n' 'Harness commands' \
		'  make build   Build Rexy and the harness CLI.' \
		'  make storage  Show local build storage and cleanup scope.' \
		'  make clean-cache  Clear local Cargo debug and compact intermediates.' \
		'  make install   Install compact Rexy binaries to ~/.local/bin.' \
		'  make package-tui  Build and test a standalone TUI archive.' \
		'  make install MACOS_SANDBOX=standard  Include the built standard guest.' \
		'  make install MACOS_SANDBOX=development  Include both built guests.' \
		'  make uninstall Remove Rexy, its server, and its helpers from the install directory.' \
		'  make tui     Open Rexy or set up a provider.' \
		'  make tui-smoke  Try Rexy in a temporary offline workspace.' \
		'  make tui-recovery  Check draft and queue recovery in tmux.' \
		'  make tui-daily  Check recall, reviewed edits, and workspace trust in tmux.' \
		'  make tui-native-acceptance  Test the installed client with the native command sandbox.' \
		'  make tui-training  Test the installed client, server, and checker in tmux.' \
		'  make tui-research  Check research guidance and source inspection in tmux.' \
		'  make tui-stream-scroll  Check scrolling during a streamed reply in tmux.' \
		'  make tui-native-prefix  Check native request prefixes and restart in tmux.' \
		'  make tui-routing  Check semantic routing in a real TUI.' \
		'  make platform-dev  Build and run the local platform.' \
		'  make platform-demo  Try the platform offline with disposable state.' \
		'  make platform-doctor  Check local platform configuration and state.' \
		'  make doctor  Check the local harness database.' \
		'  make macos-sandbox  Build the native macOS command runner.' \
		'  make macos-dev-sandbox  Build the opt-in macOS development guest (Rust and Go).' \
		'  make windows-sandbox  Build the native Windows command runner.' \
		'  make check   Run formatting, lint, test, and documentation checks.'

build:
	cargo build --locked -p harness-cli -p rexy-server -p rexy-tui

storage clean-cache:
	@python3 -B scripts/build-storage.py $@

package-tui:
	python3 -B scripts/package-tui.py

install:
	cargo build --locked --profile compact -p rexy-tui --bin rexy \
		-p rexy-server --bin rexy-server --bin rexy-task-checker --bin rexy-lua-runner
	install -d -- "$$REXY_INSTALL_BIN_DIR"
	@if [ "$$MACOS_SANDBOX" != none ]; then \
		test "$$(uname -s)" = Darwin || { echo 'macOS guests require macOS.' >&2; exit 1; }; \
		sh scripts/install-macos-sandboxes.sh "$$REXY_BUILD_BIN_DIR" "$$REXY_INSTALL_BIN_DIR" "$$MACOS_SANDBOX"; \
	fi
	install -m 755 -- "$$REXY_COMPACT_BIN_DIR/rexy$(exe_suffix)" \
		"$$REXY_COMPACT_BIN_DIR/rexy-server$(exe_suffix)" \
		"$$REXY_COMPACT_BIN_DIR/rexy-task-checker$(exe_suffix)" \
		"$$REXY_COMPACT_BIN_DIR/rexy-lua-runner$(exe_suffix)" "$$REXY_INSTALL_BIN_DIR"

uninstall:
	@test -n "$$REXY_INSTALL_BIN_DIR" || { printf '%s\n' 'Set BINDIR to the install directory.' >&2; exit 1; }
	rm -f -- "$$REXY_INSTALL_BIN_DIR/rexy$(exe_suffix)" "$$REXY_INSTALL_BIN_DIR/rexy-server$(exe_suffix)" \
		"$$REXY_INSTALL_BIN_DIR/rexy-task-checker$(exe_suffix)" \
		"$$REXY_INSTALL_BIN_DIR/rexy-lua-runner$(exe_suffix)"
	@if [ "$$(uname -s)" = Darwin ]; then \
		sh scripts/install-macos-sandboxes.sh --uninstall "$$REXY_INSTALL_BIN_DIR"; \
	fi

tui: build
	@set -eu; \
	if [ "$$(uname -s)" = Darwin ]; then \
		if [ -z "$${REXY_MACOS_SANDBOX_DIR:-}" ] && [ ! -d "$$REXY_BUILD_BIN_DIR/rexy-macos-sandbox" ] && [ -d "$$REXY_INSTALL_BIN_DIR/rexy-macos-sandbox" ]; then \
			export REXY_MACOS_SANDBOX_DIR="$$REXY_INSTALL_BIN_DIR/rexy-macos-sandbox"; \
		fi; \
		if [ -z "$${REXY_MACOS_DEV_SANDBOX_DIR:-}" ] && [ -f "$$REXY_INSTALL_BIN_DIR/rexy-macos-dev-sandbox/development" ]; then \
			export REXY_MACOS_DEV_SANDBOX_DIR="$$REXY_INSTALL_BIN_DIR/rexy-macos-dev-sandbox"; \
		fi; \
	fi; \
	exec "$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)"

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

tui-recovery: build
	python3 scripts/check-tui-recovery.py "$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)" "$$REXY_BUILD_BIN_DIR/rexy-server$(exe_suffix)"

tui-daily: build
	PYTHONDONTWRITEBYTECODE=1 python3 scripts/check-tui-daily.py "$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)" "$$REXY_BUILD_BIN_DIR/rexy-server$(exe_suffix)"

tui-native-acceptance:
	bash scripts/check-tui-native.sh

tui-research: build
	@set -eu; \
	fixture=$$(mktemp -d "$${TMPDIR:-/tmp}/rexy-research.XXXXXXXX"); \
	trap 'rm -rf -- "$$fixture"' EXIT; \
	PYTHONDONTWRITEBYTECODE=1 python3 scripts/check-tui-research.py \
		"$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)" "$$REXY_BUILD_BIN_DIR/rexy-server$(exe_suffix)" \
		--output "$$fixture/results"

tui-stream-scroll: build
	PYTHONDONTWRITEBYTECODE=1 python3 scripts/check-tui-stream-scroll.py \
		"$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)" "$$REXY_BUILD_BIN_DIR/rexy-server$(exe_suffix)"

tui-native-prefix: build
	PYTHONDONTWRITEBYTECODE=1 python3 scripts/check-tui-native-prefix.py \
		"$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)" "$$REXY_BUILD_BIN_DIR/rexy-server$(exe_suffix)"

tui-routing: build
	PYTHONDONTWRITEBYTECODE=1 python3 scripts/check-tui-routing.py \
		"$$REXY_BUILD_BIN_DIR/rexy$(exe_suffix)" "$$REXY_BUILD_BIN_DIR/rexy-server$(exe_suffix)"

tui-training:
	@set -eu; \
	fixture=$$(mktemp -d "$${TMPDIR:-/tmp}/rexy-install.XXXXXXXX"); \
	trap 'rm -rf -- "$$fixture"' EXIT; \
	$(MAKE) install DESTDIR="$$fixture" BINDIR=/bin; \
	test ! -e "$$fixture/bin/rexy-macos-sandbox"; \
	test ! -e "$$fixture/bin/rexy-macos-dev-sandbox"; \
	"$$fixture/bin/rexy$(exe_suffix)" --version; \
	PYTHONDONTWRITEBYTECODE=1 python3 scripts/check-tui-training.py "$$fixture/bin"; \
	$(MAKE) uninstall DESTDIR="$$fixture" BINDIR=/bin; \
	test ! -e "$$fixture/bin/rexy$(exe_suffix)"; \
	test ! -e "$$fixture/bin/rexy-server$(exe_suffix)"; \
	test ! -e "$$fixture/bin/rexy-task-checker$(exe_suffix)"; \
	test ! -e "$$fixture/bin/rexy-lua-runner$(exe_suffix)"

export PLATFORM_OFFLINE ?= 0
export REMOTE_DRAFTS ?= 0
export PLATFORM_STATE ?= rexy-platform-state
export PLATFORM_PORT ?= 8787
export SEED ?= 42

platform-build:
	cargo build --locked -p rexy-platform --bin rexy-platform

platform-dev platform-doctor: platform-build
	@set -eu; \
	if [ "$@" = platform-dev ]; then set -- serve --dev --port "$$PLATFORM_PORT" --seed "$$SEED"; \
	else set -- doctor --dev; fi; \
	if [ "$$PLATFORM_OFFLINE" = 1 ]; then set -- "$$@" --offline; \
	elif [ "$$REMOTE_DRAFTS" = 1 ]; then set -- "$$@" --remote-drafts; fi; \
	exec "$$REXY_BUILD_BIN_DIR/rexy-platform$(exe_suffix)" --state "$$PLATFORM_STATE" "$$@"

platform-demo: platform-build
	"$$REXY_BUILD_BIN_DIR/rexy-platform$(exe_suffix)" demo --seed "$$SEED"

doctor: build
	"$$REXY_BUILD_BIN_DIR/harness-cli$(exe_suffix)" doctor

check:
	./scripts/quality.sh

macos-sandbox:
	sh ./scripts/build-macos-sandbox.sh "$$REXY_BUILD_BIN_DIR/rexy-macos-sandbox"

macos-dev-sandbox:
	sh ./scripts/build-macos-sandbox.sh --development "$$REXY_BUILD_BIN_DIR/rexy-macos-dev-sandbox"

windows-sandbox:
	powershell -NoProfile -File ./scripts/build-windows-sandbox.ps1
