# Entry points for people and agents. Every target is a thin wrapper over scripts/.
.PHONY: help setup test test-core test-mcp test-python mcp mcp-install build play stop status package parity

help:
	@echo "make setup        check prerequisites (scripts/setup.sh; --launcher/--mcp for more)"
	@echo "make test         all offline suites: core, mcp, python (what CI runs)"
	@echo "make test-core    mineagent-core tests only (ARGS='canopy' to filter)"
	@echo "make mcp          build the MCP server;  make mcp-install  also copy to ~/.local/bin"
	@echo "make build        native-build the mod into \$$INSTANCE (default mineagent-dev)"
	@echo "make play         start that build (WORLD=DevWorld);  make stop  quit it"
	@echo "make status       list running MineAgent games"
	@echo "make package      build the distributable zip (packaging/package.sh --check)"
	@echo "make parity       Java parity checks (needs the private reference snapshot)"

INSTANCE ?= $(or $(MINEAGENT_DEV_INSTANCE),mineagent-dev)
WORLD ?= DevWorld

setup:       ; scripts/setup.sh
test:        ; scripts/test.sh
test-core:   ; scripts/test.sh core -- $(ARGS)
test-mcp:    ; scripts/test.sh mcp
test-python: ; scripts/test.sh python
mcp:         ; scripts/build-mcp.sh
mcp-install: ; scripts/build-mcp.sh --install
build:       ; scripts/dev.sh build $(INSTANCE)
play:        ; scripts/dev.sh play $(INSTANCE) $(WORLD)
stop:        ; scripts/dev.sh stop $(INSTANCE)
status:      ; scripts/dev.sh status
package:     ; packaging/package.sh --check
parity:      ; tools/parity/check.sh
