set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-Command"]

# List the commands
default:
    @just --list

# Everything that must pass before a task is done
check: fmt-check lint test deny

fmt-check:
    cargo fmt --all --check

lint:
    # Without the tests, too: they switch on functions of the library that the program does not have.
    cargo clippy --workspace -- -D warnings
    cargo clippy --workspace --all-targets -- -D warnings

# Run the tests, optionally only those matching a filter
test *filter:
    cargo nextest run --workspace {{filter}}

# Licences, known vulnerabilities, duplicate and unknown sources
deny:
    cargo deny check

# Start the app on a repository, or with the tabs of the last time
run *path:
    cargo run -p rgit -- {{ if path == "" { "" } else { quote(path) } }}

# Release speed with symbols, for a profiler
profile path=".":
    cargo run -p rgit --profile profiling -- "{{path}}"

# Start the app, save shots/window.png, stop it
shot path=".":
    cargo build -p rgit
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File tools/shot.ps1 -Repo "{{path}}"

# Click through the real window: commands on stdin, one per line (click, key, wait, screenshot x.png)
look path=".":
    cargo build -p rgit --features driver --target-dir target/driver
    $env:GPUI_KIT_DRIVER='stdin'; $env:GPUI_KIT_DRIVER_SIZE='1280x800'; $env:RGIT_SESSION='target/driver/session.json'; target/driver/debug/rgit.exe "{{path}}"

# Format and apply clippy suggestions
fix:
    cargo clippy --workspace --all-targets --fix --allow-dirty --allow-staged
    cargo fmt --all

# How long opening a repository takes, in a release build
measure path=".":
    cargo run --release -p rgit-core --example measure -- "{{path}}"
