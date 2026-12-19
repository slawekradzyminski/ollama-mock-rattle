#!/bin/bash
# Stages 0-3 of rattle/bootstrap.sh: enough for a working compiler.
# Stages 4-5 (O3 rebuild and byte-for-byte check) are skipped to save hours under emulation.
set -euo pipefail
cd /work/rattle/rattle
source bootstrap/steps.sh
rm -rf build/stage{1..3}; rm -f build/rattle; mkdir -p build/stage{1..3}
export ANTT_CACHE_DIR=$PWD/build/stage1/antt-cache
echo "Stage 0 $(date)"; build_antt; generate_sources; bootstrap/mounts/generate.sh
echo "Stage 1 $(date)"; compile_with_antt build/stage1/bootstrap
echo "Stage 2 $(date)"; compile_with_prover build/stage1/bootstrap build/stage2; build_image
link build/stage1/bootstrap build/stage2 rattle --image $image
echo "Stage 3 $(date)"; optimize build/stage2/rattle build/stage3
link build/stage2/rattle build/stage3 rattle --image $image
install build/stage3/rattle build/rattle
echo "DONE $(date)"; sha256sum build/rattle
