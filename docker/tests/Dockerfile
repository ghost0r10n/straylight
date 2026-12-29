# Compiles Straylight and runs its tests, which need no network. From the main folder:
#   docker build -f docker/tests/Dockerfile -t straylight-tests .
#   docker run --rm --network none straylight-tests
FROM rust:1.97-slim-trixie
RUN rustup component add clippy rustfmt \
 && useradd --create-home tester \
 && install -d -o tester /straylight
USER tester
WORKDIR /straylight
COPY --chown=tester . .
RUN cargo test --workspace --locked --no-run
ENV CARGO_NET_OFFLINE=true
CMD ["cargo", "test", "--workspace", "--locked"]
