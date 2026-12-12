FROM rust:1.100.1-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
RUN cargo build --locked --release -p hopterm-backup --bin hopterm-backup

FROM debian:12.15-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN install -d -m 0700 -o 10001 -g 10001 /data
COPY --from=build /src/target/release/hopterm-backup /usr/local/bin/hopterm-backup
USER 10001:10001
WORKDIR /data
ENV HOPTERM_BACKUP_DB=/data/hopterm-backup.sqlite3
ENTRYPOINT ["/usr/local/bin/hopterm-backup"]
CMD ["serve"]
