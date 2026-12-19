# The Rattle toolchain

Rattle publishes no compiler binaries. This port is built with Rattle at
commit `3237c1496bb7566637d2bacf51c67d8c984d4e56` (17 December 2026). `toolchain/Dockerfile` is an x86-64
Debian image with rustup, gcc and Bazelisk; the compiler is bootstrapped
inside it, into the Docker volume `rattle-work`.

```bash
docker build --platform linux/amd64 -t rattle-toolchain:dev toolchain
docker volume create rattle-work
docker run -d --name rattle-dev --platform linux/amd64 \
  -v rattle-work:/work -v "$PWD":/port rattle-toolchain:dev sleep infinity
docker exec rattle-dev bash -c 'cd /work && git clone --depth 1 https://github.com/anthropics/rattle.git \
  && cd rattle/antt && rustup target add x86_64-unknown-linux-musl'
docker exec -d rattle-dev bash -c '/port/toolchain/bootstrap-dev.sh > /work/bootstrap.log 2>&1'
```

`bootstrap-dev.sh` runs stages 0 to 3 of Rattle's `bootstrap.sh` and skips
the two O3 rebuilds that only check the compiler reproduces itself.
Requirements: AVX2, 32 GiB for the bootstrap (give Docker Desktop 36 GB), about
15 GB of disk. On Apple Silicon it runs emulated by Rosetta and takes most of
a day.

`scripts/build.sh` copies the sources into the volume with `tar` instead of
building in `/port`: Docker Desktop's bind mount can serve a stale copy of a
file that was just rewritten, and Bazel then builds the old one. The first
build of the crate proves Rattle's libraries again (about 8 minutes emulated);
after that a build takes under a minute.
