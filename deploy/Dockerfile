FROM ubuntu:26.04 AS base
WORKDIR /var/lib/aster
RUN chown 1000:1000 /var/lib/aster
USER 1000:1000

FROM base AS server
COPY target/release/aster-server /usr/local/bin/aster-server
ENTRYPOINT ["/usr/local/bin/aster-server", "/etc/aster/server.toml"]

FROM base AS relay
COPY target/release/aster-relay-server /usr/local/bin/aster-relay-server
EXPOSE 9443 9444
ENTRYPOINT ["/usr/local/bin/aster-relay-server", "/etc/aster/relay.toml"]
