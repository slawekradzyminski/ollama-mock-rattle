# syntax=docker/dockerfile:1
# The Rattle toolchain needs hours and 32 GiB to bootstrap, so the binary is
# built beforehand (scripts/build.sh) and this file only packages it. It is a
# static x86-64 Linux executable (musl), so the image needs no libc: scratch.
FROM scratch
COPY build/ollama-mock-rattle /ollama-mock-rattle
COPY scenarios /scenarios
ENV OLLAMA_MOCK_SCENARIOS_DIR=/scenarios
EXPOSE 11434
USER 65532:65532
# No shell in the image: the binary probes its own GET /api/version.
HEALTHCHECK --interval=10s --timeout=5s --start-period=5s --retries=6 \
    CMD ["/ollama-mock-rattle", "healthcheck"]
ENTRYPOINT ["/ollama-mock-rattle"]
