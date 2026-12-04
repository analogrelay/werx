# Run formatting, lint, and compile checks.
default: validate

validate: fmt lint check

# Check formatting without changing files.
fmt:
    cargo fmt --all -- --check

lint:
    cargo clippy --all-targets --all-features -- -D warnings

check:
    cargo check --all-targets --all-features

test:
    cargo test --all-targets --all-features

# Build this checkout in release mode and install ~/.local/bin/werx.
install:
    cargo install --path . --root "${HOME}/.local" --locked --force
