# Reescrita em Rust: estado atual (branch `rust-rewrite`)

## Commits prontos
- `34cca50` fase 1: servidor em Rust (compatível com os apps 1.5.x)
- `2c0c75a` fase 2: app nativo em egui
- `5dcdbfc` fases 3 e 4: voz com LiveKit, processamento de voz e DeepFilterNet3
- `4df41af` fase 5: vídeo, câmera e transmissão de tela

## Fase 6 (distribuição): commitada
O que ela tem:
- O botão "Atualizar agora" (`update.rs`).
- A importação das preferências do 1.5.x (`--import`).
- O instalador em Rust (`crates/installer`).
- O `cargo xtask` com `bump`, `dist` e `bridge`.
- A ponte Electron 1.6.0 (`bridge/`).
- Os `.bat`/`.sh` chamando o `cargo xtask` e o README novo.
- O código JS/Electron removido.

O que ainda está aberto:
- Gerar e testar tudo no Windows (abaixo).
- No release do Linux, o app tem cerca de 95 MB e o `.deb` cerca de 35 MB, quase tudo do libwebrtc estático.

## Compilar no Windows
- Precisa do Rust (MSVC) e do Visual Studio Build Tools (C++ e Windows SDK: `rc.exe` para o ícone, C para o `aws-lc-sys`).
- `cargo xtask dist` gera tudo para o Windows. Ainda nada foi compilado nem testado no Windows:
  só verifiquei, a partir do Linux, que o código do loopback do WASAPI e do instalador compila para o alvo Windows.

## Testes manuais pendentes (com outra pessoa)
- Voz, câmera e tela entre dois apps Rust, e entre Rust e o Electron 1.5.8 na mesma sala.
- Áudio do sistema na transmissão (Windows: deve excluir o som do próprio Concord).
- Atualização: N → N+1 pelo botão "Atualizar agora" e 1.5.8 → ponte 1.6.0 → instalador → 2.0 com o apelido importado.
- O `.deb`: instalar e abrir.

## Testes automáticos úteis
- `cargo test -p concord -- --ignored` roda os testes de voz e vídeo pelo `server/bin/livekit-server` e as prévias PNG em `target/preview/`.
