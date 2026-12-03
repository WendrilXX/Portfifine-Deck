# Portfifine — Arquitetura do backend

Referência: Elgato Stream Deck (SDK v3, docs.elgato.com). O alvo é o **fifine AmpliGame D6**
(USB 3142:0060): 15 teclas LCD em 3×5, imagens 128×128 (medido no aparelho), sem knobs nem tela de toque, e
eventos de **apertar e soltar**. O layout é idêntico ao Stream Deck MK.2 (DeviceType 0, 3×5),
então perfis e conceitos da Elgato se aplicam 1:1.

## Camadas

```
┌──────────────┐  Snapshot (estado p/ desenhar)   ┌──────────────────────────┐
│  UI (GPUI)   │ ◄──────────────────────────────── │                          │
│  editor      │ ──── Edit (comandos de edição) ─► │   core::Engine           │
└──────────────┘                                   │   (lógica pura, testável) │
┌──────────────┐  KeyDown/KeyUp                    │                          │
│ deck thread  │ ────────────────────────────────► │  perfis · páginas · pastas│
│ (HID)        │ ◄──── Face (o que mostrar) ────── │  gestos · toggles         │
└──────────────┘                                   │  troca automática         │
┌──────────────┐  app em foco                      │                          │
│ foreground   │ ────────────────────────────────► │                          │
└──────────────┘                                   └──────┬───────────────────┘
┌──────────────┐  ◄──── Run(passos) ───────────────────────┘
│ executor     │  atalhos, mídia, abrir, texto, Spotify, esperas
└──────────────┘
```

* **`deck`** — driver HID (protocolo mapeado no hardware).
* **`core` (`deckcore`)** — modelo de dados, `Engine`, parser de atalhos e protocolo IPC.
  Sem Windows, sem GPUI, sem HID: recebe `Input`, devolve `Output`. Todo comportamento
  (gestos, navegação, troca de perfil, descanso) é testado aqui.
* **`winsys`** — instância única, sinal "mostrar", iniciar com o Windows, pasta do app.
* **`portfifine`** → `portfifine.exe`, o **núcleo**: deck, engine, executor, foco, Spotify e
  ícone da bandeja. Não carrega GPUI; roda sempre (pode iniciar com o Windows em
  `--background`).
* **`editor`** → `portfifine-editor.exe`, a **interface** GPUI. Abre sob demanda (clique na
  bandeja) e encerra o processo ao fechar a janela, devolvendo toda a memória.

### Dois processos

```
portfifine.exe (sempre ligado)              portfifine-editor.exe (só ao editar)
  engine · deck · ações · bandeja  ◄─TCP──►   janela GPUI
  127.0.0.1:<porta aleatória>      JSON por linha
```

O núcleo escuta em `127.0.0.1` numa porta aleatória e grava `{port, token}` em
`%APPDATA%\Portfifine\ipc.json`. O editor precisa apresentar o token na primeira mensagem
(`Hello`); recebe o `Snapshot` atual e depois manda `Edit`s e recebe `Event`s (estado, teclas,
conexão do deck, avisos, `Focus`, `Shutdown`). Se o editor abrir sem o núcleo rodando, ele
inicia o núcleo em segundo plano. Cada executável tem sua própria instância única.

## Modelo de dados (`library.json`)

| Elgato | Portfifine | Observação |
|---|---|---|
| Profile | `Profile { id, name, apps, pages }` | `apps` = executáveis que ativam o perfil (Smart Profile) |
| Page | `Page { keys[15] }` | navegação por ações *Próxima/Anterior/Ir para página* |
| Folder (Create Folder) | `Behavior::Folder { keys[15] }` | tecla 1 (superior esquerda) vira **Voltar** automaticamente |
| Action instance + settings | `KeySlot { appearance, tap, hold }` | configurações ficam na própria tecla |
| Multi Action | `Behavior::Multi { steps }` | passos `Run` e `Wait(ms)` |
| Multi Action Switch / 2 states | `Behavior::Toggle { first, second, alt }` | alterna a cada toque; `alt` = aparência do estado 2 |
| — (não existe no Elgato) | `hold` | ação ao **segurar** ≥ 450 ms, possível porque o D6 informa quando a tecla é solta |

Arquivo salvo em `%APPDATA%\Portfifine\library.json` (gravação atômica). O `profile.json`
da versão anterior é migrado automaticamente.

## Gestos

* Tecla **sem** ação de segurar: dispara no **apertar** (menor latência, como o Elgato).
* Tecla **com** ação de segurar: espera. Soltou antes de 450 ms → toque; passou de 450 ms →
  segurar (dispara uma vez, sem esperar soltar).

## Desenho das teclas

O `Engine` calcula um `KeyFace` (título, cor, ícone, escurecido) para cada tecla visível e só
emite as que **mudaram**. A thread do deck renderiza o JPEG e guarda os rostos atuais para
redesenhar tudo numa reconexão. Trocar de página reenvia só o que é diferente — cada imagem
custa ~5–10 KB pelo USB.

## Troca automática de perfil

A cada 500 ms a thread de foco lê o executável da janela ativa. Se algum perfil lista esse
executável em `apps`, o engine troca para ele. Ao sair do app, volta para o perfil que o
usuário tinha escolhido manualmente.

## Próximas fases do backend

1. **Host de plugins compatível com o SDK da Elgato/StreamDock**: servidor WebSocket local,
   processo por plugin, handshake `{event, uuid}`, eventos `keyDown/keyUp/willAppear/
   willDisappear/didReceiveSettings`, comandos `setTitle/setImage/setState/showOk/showAlert/
   setSettings/openUrl`. Ignorar `dial*`, `touchTap`, `setFeedback*` (D6 não tem). Imagens 72/144
   px são redimensionadas para 128.
2. Importar `.streamDeckProfile` de perfis do tipo 0 (mesmo 3×5).
3. Desligar a tela após inatividade e acordar ao tocar.
