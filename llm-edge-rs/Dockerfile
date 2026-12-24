FROM rust:1.100-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked

FROM debian:bookworm-slim
COPY --from=build /src/target/release/llm-edge /src/target/release/edge-loadgen /usr/local/bin/
COPY data /data
RUN llm-edge make-tiny /data/tiny.gguf
USER nobody
ENV EDGE_ADDR=0.0.0.0:8080
EXPOSE 8080
HEALTHCHECK --interval=5s --start-period=60s CMD ["llm-edge", "healthcheck"]
ENTRYPOINT ["llm-edge"]
CMD ["serve"]
