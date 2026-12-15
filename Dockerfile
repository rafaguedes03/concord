# Imagem do servidor Concord (socket.io + LiveKit SFU) para rodar em Docker (ex.: ZimaOS)
# O binário do LiveKit vem da imagem oficial; o concord-server o encontra no PATH
FROM livekit/livekit-server:v1.13.10 AS livekit

FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
# Só o necessário para o servidor (o app desktop não entra na imagem)
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY xtask/ xtask/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p concord-server \
 && cp target/release/concord-server /concord-server

FROM alpine:3
RUN apk add --no-cache tzdata
COPY --from=livekit /livekit-server /usr/local/bin/livekit-server
COPY --from=build /concord-server /usr/local/bin/concord-server
# Downloads (version.json, ícone); no docker-compose essa pasta vira um volume
COPY server/public/ /app/server/public/

WORKDIR /app
ENV CONCORD_DATA_DIR=/app/server
EXPOSE 3456 7880 7881 7882/udp
CMD ["concord-server"]
