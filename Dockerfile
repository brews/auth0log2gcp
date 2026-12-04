# 1.100.0-stable
FROM clux/muslrust@sha256:095da3d3978d2f667d4600f629de2d73f8d617bd997ed1364e733f3a2fbff88b AS builder

WORKDIR /opt/auth0log2gcp
COPY . .
RUN cargo build --release --locked
RUN cp target/$CARGO_BUILD_TARGET/release/auth0log2gcp /auth0log2gcp

FROM gcr.io/distroless/static
COPY --from=builder /auth0log2gcp /opt/auth0log2gcp/bin/auth0log2gcp
USER 8675309:8675309
ENTRYPOINT ["/opt/auth0log2gcp/bin/auth0log2gcp"]
