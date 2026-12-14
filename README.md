<p align="center">
  <img src="docs/media/icon.svg" width="128" height="128" alt="Cloud Cord" />
</p>

<h1 align="center">Cloud Cord</h1>

<p align="center">
  <strong>Cliente Discord nativo, leve e rápido para Windows, escrito em Rust + GPUI.</strong><br/>
  Desenvolvido e mantido por <strong>Heber Freitas - Price DEV</strong>.
</p>

---

## Principais Recursos

- **Ultra leve em memória (~60–140 MB de RAM):** Interface nativa renderizada em GPU com **GPUI**, sem Electron e sem Chromium.
- **328+ Plugins integrados:** Suporte nativo ao ecossistema de plugins (Vencord/Equicord), ativáveis diretamente nas configurações.
- **Loja de Temas e QuickCSS:** Suporte a arquivos `.theme.css` (BetterDiscord/Vencord), pré-visualização instantânea de paletas, temas online e edição ao vivo de QuickCSS.
- **Cloud Cord Live (P2P Direto — Sem VPN):** Conexão ponto-a-ponto temporária pela internet com **Iroh** (QUIC + UDP hole-punching + fallback criptografado E2E) — gere um Ticket Temporário e conecte em 1 clique, sem VPN e sem abrir portas no roteador.
- **Voz e Vídeo Nativos:** Suporte a DAVE (E2EE), OpenH264, decodificação AV1 (`rav1d`), cancelamento de ruído (DeepFilterNet 3) e otimizações para transmissão.
- **Instalador Nativo em Português (Brasil) & Atualização Automática:** Instalador leve sem necessidade de administrador, com remoção automática de versões anteriores e atualização direta via GitHub Releases.

---

## Instalação (Windows)

1. Acesse a aba **[Releases](https://github.com/hebergutenberg/Cloud-Cord/releases)** deste repositório.
2. Baixe o arquivo **`CloudCord-Setup.exe`**.
3. Execute o instalador — ele instala para o seu usuário, atualiza versões anteriores automaticamente mantendo suas configurações e já deixa o **Cloud Cord** pronto para uso.

---

## Como Compilar do Código-Fonte

### Requisitos
- [Rust](https://rustup.rs/) (canal `stable`)
- `libclang` (para `bindgen` no Windows)

### Comandos
```powershell
# Compilar versão release
cargo build --release -p cloudcord

# Gerar o instalador CloudCord-Setup.exe
cargo run -p xtask -- package
```

---

## Créditos e Licença

- **Autor / Manutenção:** Heber Freitas - Price DEV
- **Licença:** GPL-3.0-or-later (veja [LICENSE](LICENSE))
