# 🎮 Concord: voz, transmissão de tela e chat

App desktop nativo (Rust) para conversar com os amigos: chamadas de voz com supressão de ruído por IA, câmera, transmissão de tela em até 1080p 60 FPS e chat com imagens. O servidor é um binário só, para hospedar em casa ou em Docker.

---

## ✨ Funcionalidades

- **Sem login:** escolha um apelido e entre. As preferências ficam salvas no computador.
- **Voz (LiveKit / WebRTC):**
  - Opus com cancelamento de eco e o mesmo filtro de voz do app antigo.
  - Supressão de ruído **DeepFilterNet3** nativa ou noise gate manual.
  - Mutar, ensurdecer, volume de 0 a 200% e mute só para você em cada pessoa, indicador de quem está falando e reconexão automática.
- **Transmissão de tela:**
  - Presets **720p 30**, **720p 60** e **1080p 60** (3, 5 e 8 Mbps, H.264).
  - Escolha de tela inteira ou janela (no Wayland, quem escolhe é o seletor do sistema).
  - No Windows, o áudio do sistema vai junto, sem o som do próprio Concord.
  - O vídeo da transmissão só é baixado quando alguém clica em "Assistir"; quem transmite vê quantas pessoas estão assistindo.
- **Câmera** em 720p 30 FPS com simulcast, grade adaptável, destaque, tela cheia e opção para ocultar quem está sem vídeo.
- **Canais** de voz e texto criados na hora; **chat** com imagens (arquivo ou Ctrl+V).
- **Atualização automática:** o app baixa a versão nova publicada no servidor e reinicia sozinho.

## 📁 Estrutura

```
crates/protocol    tipos do protocolo socket.io (compatível com os apps 1.5.x)
crates/server      concord-server: socket.io, página de download, token e processo do LiveKit
crates/app         concord: app nativo (egui + LiveKit + cpal)
crates/installer   instalador do Windows (concord.exe da página de download)
xtask              cargo xtask: versão, empacotamento e a ponte do app Electron
bridge             Concord 1.6.0 (Electron): leva quem usa o 1.5.x para o 2.0
```

---

## 🚀 Como usar

### 1. Servidor (no PC ou servidor que hospeda)
1. Copie `server/.env.example` para `server/.env` e ajuste `SERVER_URL`, `PORT` e as chaves do LiveKit. Para quem entra pelo IP público, use `LIVEKIT_USE_EXTERNAL_IP=true`.
2. Baixe o `livekit-server` da [página de releases](https://github.com/livekit/livekit/releases) e coloque em `server/bin/livekit-server` (`.exe` no Windows) ou no `PATH`. O `concord-server` o inicia sozinho.
3. Libere no roteador/firewall: **TCP 3002** (servidor), **TCP 7880** (sinalização), **TCP 7881** e **UDP 7882** (mídia).
4. Inicie o servidor: dois cliques em `INICIAR-SERVIDOR.bat`, ou `cargo run --release -p concord-server`.

Em Docker: `docker compose up -d --build` sobe o servidor local; no ZimaOS, `docker compose -f docker-compose.zima.yml up -d --build`. A imagem já traz o `livekit-server`.

### 2. App
Seus amigos abrem `http://SEU_IP:3002` e baixam:
- **Windows:** o instalador `concord.exe`, que instala em `%LOCALAPPDATA%\Concord` e cria os atalhos. Também existe a versão portátil.
- **Linux:** o pacote `concord.deb` (`sudo apt install ./concord.deb`) ou o binário portátil.

Para rodar a partir do código-fonte: `cargo run --release -p concord` (ou `INICIAR-APP.bat`).

---

## 📦 Publicar uma versão nova

```
cargo xtask bump [versão] [notas]   # Cargo.toml + server/public/version.json
cargo xtask dist                    # compila e copia os downloads para server/public/
cargo xtask dist --offline          # (Windows) instalador com o app embutido
```

Cada sistema gera os próprios arquivos:
- **Windows:** `concord-windows.exe` (app, usado pela atualização automática), `concord.exe` (instalador) e `server/concord-server.exe`.
- **Linux:** `concord-linux` (app) e `concord.deb`.

Depois de gerar, envie `server/public/` para o servidor. Atalhos: `GERAR-ATUALIZACAO.bat`, `COMPILAR-INSTALADOR*.bat` e `COMPILAR-INSTALADOR-LINUX.sh`.

### Migração do app Electron (1.5.x)
`cargo xtask bridge` gera `server/public/app.asar`, a versão **1.6.0** do app antigo. O auto-update dos apps 1.5.x baixa essa versão, que baixa o instalador do Concord 2.0 e o executa. O apelido, o servidor, a foto e as preferências de ruído vêm junto. O `version.json` mantém o `asarUrl` para isso funcionar.

---

## 🛠️ Desenvolvimento

Requisitos:
- **Rust** estável: `rustup`.
- **Windows:** Visual Studio Build Tools com C++ e o Windows SDK.
- **Linux:** `libasound2-dev`, `libglib2.0-dev`, `libgbm-dev`, `libdrm-dev`, `libxkbcommon-dev` e `pkg-config`.

| Comando | O que faz |
| --- | --- |
| `cargo test --workspace` | Testes do protocolo, do servidor (socket.io de ponta a ponta) e do app |
| `cargo test -p concord -- --ignored` | Voz e vídeo entre duas sessões pelo `livekit-server` local, e as prévias das telas em `target/preview/` |
| `cargo clippy --workspace --all-targets -- -D warnings` | Lint |

Variáveis úteis:
- `CONCORD_DEFAULT_SERVER`: endereço padrão embutido no app; sem ela, vem do `server/.env`.
- `CONCORD_CONFIG_DIR`: pasta das preferências do app.
- `RUST_LOG=debug`: logs detalhados.
