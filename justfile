# chat task runner. `just` with no args lists recipes.
# Yarn = the repo-vendored release (yarnPath in frontend/.yarnrc.yml), run via
# node — no global yarn / corepack needed, and it auto-tracks `yarn set version`.
yarn := "node " + justfile_directory() / "frontend" / `awk '/^yarnPath:/{print $2}' frontend/.yarnrc.yml`

default:
    @just --list

# Install frontend deps and git hooks.
install:
    cd frontend && {{yarn}} install
    ./install-hooks.sh

# Dev backend + frontend in parallel; one Ctrl-C tears both down.
dev:
    #!/usr/bin/env bash
    # Services: backend :8080 (DEV_AUTH, backend/.env) · frontend :5173 (Vite → proxies /api,/auth,/status)
    # Teardown kills each child + its grandchildren; never `kill 0` (hits `just`).
    set -euo pipefail
    pids=""
    cleanup() {
        trap - INT TERM EXIT
        for p in $pids; do
            pkill -P "$p" 2>/dev/null || true
            kill "$p" 2>/dev/null || true
        done
    }
    trap cleanup INT TERM EXIT
    if command -v bacon >/dev/null 2>&1; then
        ( cd backend && DEV_AUTH=1 exec bacon -j run --headless ) &
        pids="$pids $!"
    else
        ( cd backend && DEV_AUTH=1 exec cargo run -p chat-backend ) &
        pids="$pids $!"
    fi
    ( cd frontend && exec {{yarn}} dev ) &
    pids="$pids $!"
    wait

# Build the SPA then the release binaries.
build:
    cd frontend && {{yarn}} build
    cargo build --release --workspace

# Lint + format + typecheck everything (mirrors CI and pre-commit).
check:
    cargo clippy --workspace --all-targets -- -D warnings
    cargo fmt --all -- --check
    cd frontend && {{yarn}} validate

# Run Rust workspace + frontend unit tests.
test:
    cargo test --workspace
    cd frontend && {{yarn}} test:run

# Run frontend Playwright e2e suite.
e2e:
    cd frontend && {{yarn}} test:e2e
