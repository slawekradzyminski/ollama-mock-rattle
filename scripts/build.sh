#!/usr/bin/env bash
# Builds build/ollama-mock-rattle with Bazel inside the `rattle-dev` toolchain
# container (see toolchain/README.md), runs the unit tests, then optionally
# builds the image.
#
#   scripts/build.sh            # binary (proved memory safe) and unit tests
#   scripts/build.sh --image    # and the image ollama-mock-rattle:local
#
# The sources are copied into the container's volume with tar on every run:
# Docker Desktop's bind mounts can serve a stale copy of a file that was just
# rewritten, and Bazel then builds the old one.
set -euo pipefail
cd "$(dirname "$0")/.."

container="${RATTLE_CONTAINER:-rattle-dev}"
work=/work/port
docker exec "$container" bash -c "mkdir -p $work && find $work -mindepth 1 -maxdepth 1 ! -name 'bazel-*' -exec rm -rf {} +"
tar -c --no-xattrs --no-mac-metadata --exclude='./bazel-*' --exclude=./build --exclude=./.git --exclude=./toolchain/cache . \
  | docker exec -i "$container" tar -x -C "$work"
docker exec "$container" bash -c "cd $work && bazel build //:ollama_mock_rattle && bazel test //:unit_tests"
mkdir -p build
rm -f build/ollama-mock-rattle
docker exec "$container" bash -c "cd $work && cp -fL bazel-bin/ollama_mock_rattle /tmp/ollama-mock-rattle"
docker cp "$container:/tmp/ollama-mock-rattle" build/ollama-mock-rattle
file build/ollama-mock-rattle 2>/dev/null || true

if [[ "${1:-}" == "--image" ]]; then
  docker build --platform linux/amd64 -t ollama-mock-rattle:local .
fi
