# Build environment for Rattle: x86-64 Linux only (runs emulated on Apple Silicon).
FROM --platform=linux/amd64 debian:trixie
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl git python3 xz-utils zip unzip file \
    && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:/usr/local/bin:$PATH
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
RUN curl -sSfL -o /usr/local/bin/bazel \
      https://github.com/bazelbuild/bazelisk/releases/download/v1.27.0/bazelisk-linux-amd64 \
    && chmod +x /usr/local/bin/bazel
WORKDIR /work
