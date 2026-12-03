# Portfifine — Roadmap

Plano para cobrir tudo o que o fifine Control Deck oferece (estudado em 2026-12-02) e ir além,
sempre dentro dos limites do **AmpliGame D6**: 15 teclas 128×128, sem knobs, sem touchbar.
Cada fase termina com testes automáticos + teste no aparelho + commit.

Legenda: ⬜ a fazer · 🟨 em andamento · ✅ pronto

## Já entregue

✅ Driver do D6 (protocolo, 128 px, numeração imagem/entrada) · ✅ núcleo `deckcore`
(perfis, páginas, pastas, tocar/segurar, alternar, multi-ação, troca automática) · ✅ ações:
atalho, mídia, abrir, texto, brilho, Spotify nativo · ✅ núcleo leve (13 MB) + editor sob demanda
· ✅ bandeja, iniciar com o Windows, descanso de tela · ✅ editor estilo Elgato com arrastar e
soltar · ✅ pacotes de ícones (SVG/PNG/JPG) com busca · ✅ importar perfis Fifine/Elgato · ✅ logs,
recuperação do núcleo, aviso da Fifine · ✅ instalador

---

## Fase 1 — Ações essenciais ✅ (testada no D6 em 2026-12-02)

Ações que a Fifine tem nativas e que cobrem o uso diário. Tudo no núcleo (`deckcore` descreve,
`portfifine/actions.rs` executa) + catálogo e editores no editor.

| # | Ação | Como | Pronto quando |
|---|---|---|---|
| 1.1 | **Volume do sistema** (+, −, definir %, mudo) | Core Audio `IAudioEndpointVolume` (dispositivo padrão de saída) via crate `windows` | tecla muda o volume e mostra o nível |
| 1.2 | **Mutar microfone** | Core Audio no dispositivo padrão de captura | tecla alterna e **mostra o estado** (mic ligado/desligado) em tempo real, mesmo se mudar por fora |
| 1.3 | **Soundboard** (tocar, parar tudo) | crate `rodio` (wav/mp3/ogg/flac), volume por som, modo "tocar/parar no mesmo botão" | toca sem travar outras teclas; "parar tudo" corta todos |
| 1.4 | **Atalhos do Windows prontos** | mostrar área de trabalho, Gerenciador de Tarefas, calculadora, configurações (`ms-settings:`), bloquear (`LockWorkStation`), suspender | cada um funciona com 1 toque |
| 1.5 | **Mouse** (clique esq./dir./meio, duplo, rolar, mover) | `SendInput` com `MOUSEINPUT` | clique e rolagem funcionam na janela em foco |
| 1.6 | **Ir para a página N** | `Nav::Page` já existe no engine; falta editor | navega para a página escolhida |
| 1.7 | **Indicador de página** | nova face dinâmica "2/3" calculada pelo engine | mostra a página atual e atualiza ao navegar |
| 1.8 | **Multi-ação aleatória** | engine sorteia um passo/ação da lista | cada toque executa um item diferente |
| 1.9 | **Multi-ação em ciclo** ("roda" da Fifine) | engine guarda o índice por tecla; cada toque executa o próximo | volta ao primeiro depois do último; face mostra o item atual |
| 1.10 | **Carrossel** | engine avança sozinho a cada N s (usa o `Tick`) e mostra o item atual; toque executa | troca de face no tempo certo |

Testes: engine (aleatória, ciclo, carrossel, indicador), parser/IDs de áudio, teste manual de cada
ação no D6.

## Fase 2 — OBS Studio nativo ✅ (testada com o OBS 33 em 2026-12-02)

| # | Item | Como |
|---|---|---|
| 2.1 | Conexão | cliente **obs-websocket v5** (porta 4455, autenticação SHA-256) em thread própria no núcleo; reconecta sozinho; host/porta/senha na aba Sistema |
| 2.2 | Ações | gravar (iniciar/parar/pausar), transmitir, **trocar de cena**, **mostrar/ocultar fonte**, mutar fonte de áudio, câmera virtual, salvar replay, modo estúdio, captura de tela |
| 2.3 | Estado ao vivo nas teclas | gravando/ao vivo em vermelho, cena ativa destacada, fonte oculta esmaecida (eventos do OBS → engine) |
| 2.4 | Editor | listas de cenas e fontes **buscadas do OBS** (pedido editor → núcleo → OBS) em vez de digitar nomes |

Pronto quando: com o OBS aberto, gravar, trocar de cena e ocultar fonte funcionam e as teclas
refletem o estado mesmo se mudar pelo próprio OBS.

## Fase 3 — Visual animado e aparência ✅ (testada no D6 em 2026-12-03)

| # | Item | Como |
|---|---|---|
| 3.1 | **Medir a vazão do D6** | exemplo `fps_probe`: quantas imagens/s o USB aguenta (define o limite de animação) |
| 3.2 | **GIF animado por tecla** | decodificar quadros (`image`), respeitar o tempo de cada quadro, limitar FPS pelo medido em 3.1; só teclas visíveis animam |
| 3.3 | **Fundo animado no deck inteiro** | GIF/vídeo cortado em 3×5; vídeo convertido para quadros na importação (Media Foundation do Windows, sem ffmpeg); teclas com ação ficam por cima |
| 3.4 | **Rotação do deck** (0/90/180/270) | remapear posições + girar imagens; opção na aba Sistema |
| 3.5 | **Título completo** | posição (topo/meio/base), tamanho, cor e contorno |
| ~~3.6~~ | ~~Logo de inicialização (800×480)~~ | **descartado**: o SDK oficial da Mirabox avisa que o logo é gravado na ROM, não deve ser regravado com frequência e parâmetros errados podem inutilizar o aparelho. Use o app da Fifine se quiser trocar o logo. |
| ~~3.7~~ | ~~Fundo pela tela única~~ | **descartado** pelo mesmo motivo (não existe comando de fundo em RAM; só o logo em ROM). O fundo animado é feito recortando nas 15 teclas. |

**Medição do USB (3.1, `cargo run --release -p deck --example fps_probe`):** 1 tecla aceita ~240 imagens
detalhadas/s; 15 teclas com imagens lisas ~158 quadros/s; **15 teclas com imagens detalhadas
(~7 MB/s) travou o deck, que reiniciou o USB sozinho em ~3 s**. Orçamento adotado: ≤ 15 quadros/s
por tecla, ≤ 60 atualizações de tecla/s no total e ≤ 1,5 MB/s, com quadros pré-comprimidos.

## Fase 3½ — Aparelho e configurações (o que a tela de Configurações da Fifine tem) ✅ (testada em 2026-12-03)

| # | Item | Como |
|---|---|---|
| 3½.1 | Número de série ✅ · ~~versão do firmware~~ | **firmware descartado**: o D6 não tem *feature reports*, não responde a comandos de consulta (`CONNECT`, `QUCMD`) e não põe a versão nos textos do USB; a Fifine usa um protocolo próprio sem documentação |
| 3½.2 | Exportar / importar perfil (cena) | `.portfifine` (JSON + imagens zipadas) e exportar para `.streamDeckProfile` |
| 3½.3 | Restaurar o aparelho / apagar configurações | botão com confirmação; limpa as teclas e volta ao padrão |
| 3½.4 | Abrir a pasta do app | atalho para `%APPDATA%\Portfifine` (logs, ícones, imagens) |
| 3½.5 | Detectar a Fifine e avisar | ✅ já feito |
| 3½.6 | Vários aparelhos | o menu "D6 / D6 PRO_1713" da Fifine: listar e escolher o deck quando houver mais de um |

Pronto quando: GIF roda liso no aparelho sem atrasar o toque das teclas, e a rotação deixa
imagem e toques corretos nas 4 orientações.

## Fase 4 — Plugins: aba de gerenciamento + host (SDK Elgato / StreamDock) ✅ (testada no D6 em 2026-12-03)

Traz de volta os plugins de terceiros (VolumeController, VS Code, Window Changer, Discord,
Streamlabs, YouTube, vMix…) e abre o catálogo do Elgato. Igual à aba de plugins da Fifine:
**ver, ativar/desativar, instalar e desinstalar**.

### Aba "Plugins" no editor

| # | Item | Como |
|---|---|---|
| 4.A | Lista de plugins | nome, ícone, versão, autor, de onde veio (Portfifine / Fifine / Elgato) e as ações de cada um |
| 4.B | Ativar / desativar | desativado = o processo não roda e as ações somem da biblioteca, sem apagar nada |
| 4.C | Instalar | arquivo `.streamDeckPlugin` / `.zip` (baixado do site da Mirabox, do Marketplace do Elgato ou do GitHub), com validação do manifesto e proteção contra zip-slip |
| 4.D | Desinstalar | para o processo, remove a pasta e avisa quais teclas usavam o plugin |
| 4.E | Reaproveitar | plugins já instalados na Fifine/Elgato aparecem prontos para ativar, sem copiar nada |
| 4.F | "Baixar" | lista curada de plugins open-source com download **por HTTPS** (GitHub Releases) |

> **Loja Mirabox Space:** revista em 2026-12-03 e planejada na Fase 4½, com proteções (os arquivos
> só vêm do CDN da Mirabox por HTTPS).

### Host (fazer os plugins funcionarem)

| # | Item | Como |
|---|---|---|
| 4.1 | Servidor | WebSocket local no núcleo; um processo por plugin com `-port -pluginUUID -registerEvent -info` |
| 4.2 | Runtime | `.exe` direto; plugins Node usam o Node do sistema ou o que a Fifine instalou; aviso se faltar |
| 4.3 | Protocolo | eventos `keyDown/keyUp/willAppear/willDisappear/didReceiveSettings/didReceiveGlobalSettings/systemDidWakeUp/deviceDidConnect`; comandos `setTitle/setImage/setState/showOk/showAlert/setSettings/getSettings/set·getGlobalSettings/openUrl/logMessage/switchToProfile`. Ignorar `dial*`, `touchTap`, `setFeedback*` |
| 4.4 | Configuração do plugin | o "Property Inspector" é HTML: janela WebView2 pequena aberta só ao configurar |
| 4.5 | Catálogo | plugins aparecem na biblioteca do editor; instalar `.streamDeckPlugin`; reaproveitar os instalados na Fifine/Elgato |
| 4.6 | Importação | perfis importados passam a ligar as teclas de plugin às ações certas |

Pronto quando: os 4 plugins instalados no PC (VolumeController, VS Code, Window Changer, Spotify em
C#) funcionam no Portfifine com as configurações próprias de cada um.

## Fase 4½ — Loja (catálogo da Mirabox, o mesmo da Fifine) ✅ (testada no D6 em 2026-12-03)

A loja da Fifine é uma página React local (`fifine Control Deck\store\page`). Ela não é da Fifine:
é o catálogo da Mirabox/StreamDock, o mesmo para várias marcas, e quase todos os itens marcam o D6
como compatível. Levantado em 2026-12-03 (só a lista, nenhum arquivo baixado):

| Pedido | O que vem | Formato do arquivo |
|---|---|---|
| `GET http://47.106.243.57:8088/getPlugByCount?state=1&classify=` | 238 plugins (237 com Windows) | `.zip` com uma pasta `*.sdPlugin` |
| `…state=2` | 56 pacotes de ícones | `.zip` com uma pasta `*.sdIconPack` |
| `…state=3` | 30 perfis prontos | `.streamDockProfile` |
| `GET …/incDownloadsById?id=` | soma +1 no contador de downloads | — |

Cada item traz `id, title, auther, versions, overview, classify, headurl` (ícone), `download`,
`downloads, ratings, win, mac, device, information, helplink`. Os arquivos ficam em
`cdn.key123.vip` / `cdn2.key123.vip` (Aliyun); o CDN responde por **HTTPS** mesmo quando o link
do catálogo vem como `http://`. A lista **não** tem HTTPS.

### Proteções (sem elas não entra)

| # | Regra | Por quê |
|---|---|---|
| L.1 | Arquivos **só** de `cdn.key123.vip` e `cdn2.key123.vip`, sempre trocando `http://` por `https://`; qualquer outro endereço é recusado | a lista vem sem criptografia; se alguém na rede trocar um link, o download para |
| L.2 | Limite de tamanho (plugins 200 MB, ícones 50 MB) e download para uma pasta temporária | arquivo gigante ou truncado não chega a ser instalado |
| L.3 | Mesma validação do instalador da Fase 4 (uma pasta `.sdPlugin`/`.sdIconPack`, `manifest.json`, proteção contra zip-slip) | o arquivo da loja é tratado como qualquer arquivo de fora |
| L.4 | Confirmação antes de instalar plugin: nome, autor, versão, tamanho e o aviso "é um programa de terceiros" | plugin é `.exe` sem assinatura; a decisão é do usuário |
| L.5 | Texto da lista mostrado como texto puro; links "Ajuda" só abrem `https://` no navegador | o conteúdo vem de terceiros |
| L.6 | O Portfifine nunca abre a loja sozinho: a lista só é buscada quando a Loja é aberta | nada de tráfego escondido |

### Interface

| # | Item | Como |
|---|---|---|
| L.A | Entrada | botão **"Loja"** nas abas Plugins e Ícones (as 5 abas da lateral ficam como estão) |
| L.B | Tela da loja | ocupa a área do deck + inspetor, com "← Voltar ao deck"; abas **Plugins · Ícones**; busca, categoria (`classify`) e ordem (mais baixados / mais recentes) |
| L.C | Cartão | ícone, nome, autor, versão, downloads e uma linha de descrição; clicar abre o detalhe (descrição inteira, compatibilidade, ajuda) |
| L.D | Instalar | botão vira barra de progresso → "Instalado ✓"; plugin já instalado mostra "Instalado" (ou "Atualizar" se a versão for diferente) |
| L.E | Depois de instalar | plugin: núcleo recarrega e as ações aparecem na biblioteca; ícones: pacote aparece na galeria |
| L.F | Sem internet / servidor fora | mensagem clara com "Tentar de novo"; mostra a última lista salva, se houver |
| L.G | Cache | lista salva em `%APPDATA%\Portfifine\store\catalog.json` (vale 6 h); miniaturas em `store\thumbs\` (só do CDN, por HTTPS) |
| L.H | Filtro | esconde itens sem Windows (`win != 1`) e os que não citam o D6 (o catálogo escreve `D6`, `D6D` ou `D6-Pro`) |

### Por dentro

| # | Item | Como |
|---|---|---|
| L.1i | Cliente HTTP | `ureq` com `rustls` no editor (sem OpenSSL); timeout de 20 s; User-Agent genérico |
| L.2i | Módulo `store.rs` (editor) | `fetch_catalog()`, `thumbnail(url)`, `download(item, progresso)`; validação de host (L.1) testada |
| L.3i | Instalação | reaproveita `plugin_install::install` e `icons::import` (aceitam `.zip`) + `Edit::ReloadPlugins` |
| L.4i | Contador | **não** chama `incDownloadsById` (decidido: nenhum pedido a mais ao servidor HTTP) |
| L.5i | Testes | host permitido/recusado, troca http→https, limite de tamanho, catálogo com campos faltando, zip da loja com a estrutura real |

### Etapa 2 — Perfis prontos ✅ (testada no D6 em 2026-12-03)

Catálogo `state=3`: 24 perfis para Windows marcados como compatíveis com o D6D. As categorias são
modelos da Mirabox: **293S** e **293V2** têm 15 teclas (3×5, igual ao D6); **N3** tem 6 teclas e
botões giratórios.

| # | Item | Como |
|---|---|---|
| P.1 | Formato | zip com `manifest.json` na raiz (a página atual, `Pages.Current`), as outras páginas em `profiles/<id>.sdProfile/` e as imagens em `Images/` |
| P.2 | Conversão | o mesmo importador dos perfis da Fifine/Elgato; páginas vazias no fim são descartadas |
| P.3 | Mídia | a Fifine numera diferente do Elgato: 0 anterior · 1 tocar/pausar · 2 próxima · 3 parar · 4 mudo · 5 volume + · 6 volume − |
| P.4 | Sem equivalente | botões giratórios (o D6 não tem) e "Scene Shift" (trocar perfil) são pulados; o resto fica com imagem e título |
| P.5 | Proteções | só do CDN por HTTPS, até 50 MB, até 2.000 arquivos e 200 MB descompactados, sem caminhos fora da pasta |
| P.6 | Interface | aba **Perfis** na Loja (também em Perfil → Loja); os de 15 teclas aparecem primeiro; "Adicionar" cria um perfil novo e já o ativa, sem mexer nos outros |

Pronto quando: instalar um plugin (ex.: *System Monitor*) e um pacote de ícones pela Loja do
Portfifine, com a Fifine fechada, e usar os dois no D6 ✅. Etapa 2: adicionar um perfil pronto e
usar no D6 ✅.

## Fase 5 — Acabamento e publicação ⬜

| # | Item |
|---|---|
| 5.1 | README novo (o que é, instalar, compilar) + repositório público próprio (Portfifine-Deck) |
| 5.2 | Atualização automática pelas releases do GitHub (avisa e baixa o instalador novo) |
| 5.3 | Idiomas: português e inglês |
| 5.4 | Guia de primeiros passos na primeira abertura (inclui desligar a Fifine da inicialização) |
| 5.5 | Nota sobre o SmartScreen (executável não assinado) no README |

## Fora do escopo (decidido)

* **Atualizar firmware** do deck — risco de inutilizar o aparelho. A Fifine tem um
  `FirmwareUpgradeTool.exe` próprio; atualização fica com o app deles.
* **Touchbar, knobs, Siri/Launchpad** — o D6 não tem / são do Mac.
