<div align="center">

<img src="docs/media/icon.svg" alt="Ícone Cloud Cord" width="128" height="128">

# Cloud Cord

**Cliente Discord nativo para desktop escrito em Rust + GPUI — leve, rápido, sem Electron e sem Chromium.**<br/>
Desenvolvido e mantido por **Heber Freitas - Price DEV**.

<p>
  <a href="https://github.com/hebergutenberg/Cloud-Cord/releases/latest">
    <img src="https://img.shields.io/badge/Baixar%20para%20Windows-0EA5E9?style=for-the-badge&logo=windows&logoColor=white" alt="Baixar Cloud Cord para Windows">
  </a>
</p>

<p>
  <img src="https://img.shields.io/github/v/release/hebergutenberg/Cloud-Cord?style=flat-square&label=release&color=0EA5E9" alt="Release">
  <img src="https://img.shields.io/github/downloads/hebergutenberg/Cloud-Cord/total?style=flat-square&color=1E293B" alt="Downloads">
  <img src="https://img.shields.io/badge/plataforma-Windows%2010%20%2F%2011-1E293B?style=flat-square" alt="Plataforma">
  <img src="https://img.shields.io/badge/Rust%20%2B%20GPUI-1E293B?style=flat-square&logo=rust&logoColor=white" alt="Rust + GPUI">
  <img src="https://img.shields.io/badge/licença-GPL--3.0--or--later-1E293B?style=flat-square" alt="Licença">
</p>

</div>

<p align="center">
  <img src="docs/media/demo.gif" alt="Cloud Cord em execução: alternando servidores, abrindo chat, perfil e lista de plugins" width="100%">
</p>

---

## Por que o Cloud Cord?

O cliente oficial do Discord roda sobre Electron (Chromium + Node.js), consumindo facilmente **500 MB a 1,5 GB de RAM** apenas em repouso. O **Cloud Cord** substitui toda a camada web por uma interface nativa acelerada por GPU (**GPUI**) e um backend 100% em **Rust**, entregando inicialização instantânea, rolagem fluida e consumo drasticamente menor de memória e CPU.

### Memória e consumo (medido localmente)

| Métrica | Cliente Oficial (Electron) | Cloud Cord (Rust + GPUI) |
| :--- | :---: | :---: |
| **RAM em repouso (chat aberto)** | ~550–900 MB | **~60–140 MB** |
| **Processos em segundo plano** | 6 a 10 processos Chromium | **1 único executável nativo** |
| **Tamanho do instalador** | ~120+ MB | **~45 MB** |
| **Motor de renderização** | Chromium / WebView | **GPU Nativa (Direct3D / GPUI)** |

---

## Capturas de Tela e Temas

| Mensagens Diretas e Perfil | Chamada de Voz |
| :---: | :---: |
| <img src="docs/media/dm-profile.webp" alt="Mensagem direta com painel de perfil aberto"> | <img src="docs/media/voice-call.webp" alt="Canal de voz com vários participantes em chamada"> |
| **Go Live (Compartilhamento de Tela)** | **Plugins Integrados** |
| <img src="docs/media/go-live.webp" alt="Compartilhamento de tela com Go Live"> | <img src="docs/media/plugins.webp" alt="Lista de plugins integrados nas configurações"> |
| **Seletor de Emojis** | **Aparência e Loja de Temas** |
| <img src="docs/media/pickers.webp" alt="Seletor de emojis aberto sobre o chat"> | <img src="docs/media/settings.webp" alt="Configurações de aparência com lista de temas"> |
| **Quick Switcher (`Ctrl+K`)** | **Tema Claro** |
| <img src="docs/media/quick-switcher.webp" alt="Quick switcher listando canais recentes e menções"> | <img src="docs/media/hero-light.webp" alt="Canal de texto de servidor no tema claro"> |

---

## Recursos Técnicos

### Chat e Social
- Servidores, pastas, canais de texto, tópicos (threads), fóruns, DMs e grupos.
- Markdown completo, blocos de código com destaque de sintaxe, embeds, anexos, stickers (Lottie/APNG/WebP), emojis customizados e reações.
- Quick Switcher (`Ctrl+K`), busca de mensagens, menções, inbox e perfis completos com badges e efeitos de nome.

### Voz, Vídeo, Go Live e P2P Direto
- **Voz nativa com DAVE (E2EE):** Criptografia ponta-a-ponta MLS (`openmls` / `davey`), áudio Opus (`opus2`), captura/reprodução nativa (`cpal` / `dc-winaudio`) e cancelamento de ruído por IA (**DeepFilterNet 3** + WebRTC APM).
- **Vídeo e Go Live:** Codificação H.264 (**OpenH264** por padrão para máxima compatibilidade + Media Foundation opcional), decodificação **AV1** (`rav1d`) e **H.264/HEVC**, negociação explícita de `MEDIA_SINK_WANTS` (`OP 15`) e controle seguro de bitrate (até 6 Mbps).
- **Cloud Cord Live (P2P Direto — Sem VPN):** Integrado em **Configurações → CloudCord → Live P2P**, utiliza **Iroh** (`QUIC` + UDP hole-punching + relay criptografado E2E). Permite criar uma sala temporária pela internet com um único **Ticket Temporário (`cc-p2p-...`)**, sem precisar de VPN nem abrir portas no roteador.

### Plugins Integrados (328+)
- Ecossistema completo de plugins nativos em Rust (compatível com as funções mais populares de Vencord/Equicord), organizados por categoria e ativáveis instantaneamente nas configurações. Veja a lista em [PLUGINS.md](PLUGINS.md).

### Temas, Loja de Temas e QuickCSS
- Suporte a arquivos `.theme.css` (BetterDiscord / Vencord), temas online via URL e editor **QuickCSS** com hot-reload automático.
- Loja de Temas com pré-visualização instantânea de paletas e botões de **Ativar / Desativar** em Português (Brasil).

### Backup & Restore e Integração Desktop
- Exportação e importação completa de configurações, plugins ativos, temas e QuickCSS.
- Bandeja do sistema (System Tray), notificações nativas do Windows, atalhos globais (`dc-hotkey`), detecção de jogos (`dc-detect`), Rich Presence (`dc-rpc`) e Game Overlay (`dc-overlay`).

---

## Instalação (Windows)

### Instalador (Recomendado)
1. Baixe **`CloudCord-Setup.exe`** na página de [Releases](https://github.com/hebergutenberg/Cloud-Cord/releases/latest).
2. Execute o instalador nativo em **Português (Brasil)**:
   - Instala apenas para o seu usuário (não exige permissão de administrador).
   - Detecta, encerra e substitui versões anteriores automaticamente, preservando todas as suas configurações.

### Atualizações Automáticas
O **Cloud Cord** verifica automaticamente novas versões em `https://api.github.com/repos/hebergutenberg/Cloud-Cord/releases/latest`, valida o pacote e aplica a atualização de forma silenciosa na inicialização ou pela aba **Configurações → Updates**.

---

## Arquitetura do Projeto

O workspace Rust é modularizado em crates dedicados:

- `app/` — Aplicação principal em GPUI, telas, chat, configurações, temas, plugins e atualizador.
- `crates/dc-gateway` — Conexão WebSocket com o Gateway do Discord, zlib-stream e reconexão.
- `crates/dc-voice` — Motor de voz/vídeo, RTP/SRTP, DAVE (E2EE), mixer e Go Live (`stream_conn`).
- `crates/dc-media` — Captura de tela/câmera, encoders (OpenH264 / Media Foundation) e decoders (`rav1d` AV1 / H.264 / HEVC).
- `crates/cloudcord-live` — Motor P2P direto (**Iroh** QUIC NAT-traversal + sinalização criptografada v4 ChaCha20-Poly1305 + WebRTC).
- `crates/dc-themes` — Motor de parsing CSS de temas BetterDiscord/Vencord e QuickCSS para GPUI.
- `crates/dc-setup` — Instalador nativo Win32 do Cloud Cord (pt-BR).
- `crates/dc-state`, `crates/dc-http`, `crates/dc-auth`, `crates/dc-proto`, `crates/dc-clips`, `crates/dc-overlay`, `crates/dc-rpc`, `crates/dc-detect`, `crates/dc-hotkey` — Subsistemas de estado, rede, autenticação, clipes, overlay e integração desktop.

---

## Como Compilar do Código-Fonte

### Requisitos
- **Rust** (`stable`)
- **`libclang`** (para `bindgen` no Windows — defina `LIBCLANG_PATH`)

### Comandos
```powershell
# Compilar o cliente em modo release
cargo build --release -p cloudcord

# Compilar o instalador nativo
cargo build --release -p dc-setup

# Gerar o pacote CloudCord-Setup.exe
cargo run -p xtask -- package
```

---

## Créditos e Licença

- **Desenvolvimento e Manutenção:** Heber Freitas - Price DEV
- **Licença:** GNU General Public License v3.0 or later ([LICENSE](LICENSE))
