# Cloud Cord Live — transportes de mídia

Este crate mantém os transportes do Cloud Cord Live separados da conexão com o
Discord. `p2p` e `sfu` são features opcionais e permanecem desligadas por
padrão neste crate; o binário `cloudcord` ativa `live-p2p` por padrão. O perfil
P2P passou por `cargo check --offline --locked` em 2026-12-07 após a mudança no
recebimento de arquivos; a feature cliente SFU passou por check Windows em
2026-12-06. Isso comprova compilação, não execução ou interoperabilidade.

## WebRTC P2P local

Com `p2p`, duas pontas Cloud Cord usam um relay WebSocket iniciado pelo host
para trocar SDP e candidatos ICE. O convite aleatório e o handshake autenticado
protegem a sinalização; o relay não encaminha mídia. A conexão WebRTC tenta uma
rota direta por interfaces locais, sem STUN/TURN público, então o modo atual é
limitado a LAN ou redes com rota privada entre as pontas.

A tela usa H.264 Baseline até 720p/30. O áudio do sistema pode ser compartilhado
como opção separada, depois de conectar, e pode ser encerrado sem interromper a
tela. Não é áudio de microfone. A interface permite parar a captura ou encerrar
a sala. Webcam está integrada aos perfis P2P/SFU, mas captura em dispositivo
real e sessão entre duas pontas ainda não foram comprovadas. O P2P não inclui
fallback por rede pública.

### Transferência de arquivos

O DataChannel confiável aceita arquivos de até 2 GiB por transferência. O
destinatário precisa aceitar e escolher o destino; o Cloud Cord verifica
tamanho, sequência e SHA-256 e publica o arquivo sem substituir um destino
existente. O recebimento usa temporário local e remove dados incompletos no
encerramento normal. `tempfile 3.27.0` fornece `persist_noclobber`; no Windows,
MoveFileExW sem flag de substituição permite usar volumes exFAT/FAT32 sem
depender de hard links. Uma queda abrupta pode deixar `.part` ou `.probe`.
Runtime de duas instâncias e transferência real continuam sem verificação.

Os leitores de faixas remotas ficam associados à sessão e são abortados e
aguardados no encerramento. O registro de leitores não bloqueia os callbacks
WebRTC; ao encerrar, a sessão fecha os canais de callback antes do par. A tarefa
de sinalização também recebe prazo; se não terminar, é abortada e aguardada.

## SFU auto-hospedado com LiveKit

`sfu::connect` recebe URL `ws://` ou `wss://` local e token temporário emitido
por processo confiável. O cliente rejeita hosts públicos, credenciais na URL e
tokens vazios; a chave permanente do servidor não pertence ao desktop. O código
da interface integra conexão, publicação opcional da tela e do áudio do sistema
e recepção de faixas remotas. A feature cliente `live-sfu` passou por
`cargo check --offline --locked` no Windows em 2026-12-06; o fluxo não foi
exercitado.

Se o cancelamento chegar durante `Room::connect`, a interface mantém a tentativa
ativa até ela terminar e fecha a sala caso conecte. Isso evita descartar no meio
do handshake uma operação de conexão nativa; o cancelamento pode aguardar as
tentativas configuradas no SDK.

Depois de conectar, a interface fecha a sala explicitamente e aguarda o
encaminhador de eventos; se a sessão for descartada por um caminho excepcional,
o encaminhador é abortado como proteção de último recurso. O fechamento graceful
do SDK deve ser chamado explicitamente, pois `Drop` não pode aguardá-lo.

Não usar LiveKit Server `v1.13.11`, bloqueado pela pendência DTLS. Nenhum
serviço LiveKit foi instalado ou iniciado.

## Rede, dependências e validação

- A revisão estática não encontrou exporter de analytics do cliente. Em
  runtime, o SFU só tenta conectar ao endpoint local escolhido; não há endpoint
  LiveKit Cloud, relay público, TURN ou STUN público configurado pelo Cloud
  Cord.
- O caminho SFU usa `libwebrtc` nativo via FFI. Se não encontrar o artefato no
  cache, `webrtc-sys-build 0.3.21` busca
  `webrtc-win-x64-release.zip` em um release do GitHub durante a build Windows.
  O ZIP foi baixado para auditoria e seu SHA-256 confere com o digest publicado
  pelo GitHub. A API marca essa release como pré-lançamento. O build script não
  verifica o digest por conta própria; a licença e a proveniência completa do
  binário seguem pendentes. Isso é tráfego de build, não telemetria do app.
- Os arquivos `.crate` de `libwebrtc 0.4.2`, `webrtc-sys 0.3.55` e
  `webrtc-sys-build 0.3.21` conferem com os checksums do `Cargo.lock`. As fontes
  correspondentes estão em `work/livekit-sdk-audit/` para revisão.
- O SDK LiveKit tem relato upstream de retenção de memória por ciclo de
  publicação de vídeo no Windows; impacto e mitigação ainda não foram validados
  no Cloud Cord.
- `COMPILES: PASS` para o workspace Windows com `cargo check --offline --locked
  --workspace --all-features` em 2026-12-08; esse check inclui os recursos SFU
  e issuer. `RUNS: não executado`; `PROVEN: nenhum fluxo de chamada comprovado`.
  A compilação não libera a execução: mantenha SFU desligada até concluir os
  gates de segurança, proveniência/licença e runtime isolado.
