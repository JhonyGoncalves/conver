# Conver

Conversor universal para Windows (imagens, vídeo, áudio, PDF, downloads, OCR, remover fundo), em Rust com interface egui.
Repositório público: https://github.com/JhonyGoncalves/conver (licença MIT). O código, os comentários, a interface e
as mensagens de commit são em **português**.

## Comandos

```powershell
cargo run --release                                   # rodar (precisa das ferramentas de Conver\bin, veja abaixo)
cargo test --release -- --nocapture --test-threads 1  # todos os testes (sempre com 1 thread: usam porta TCP, registro, áudio)
cargo test --release -- --nocapture remove_background # um teste só
powershell -ExecutionPolicy Bypass -File build.ps1 -Repo JhonyGoncalves/conver   # gera dist\ (portátil, instalador, SHA256)
```

Antes dos testes, ponha `Conver\bin` no PATH na mesma sessão: `$env:PATH = "$PWD\Conver\bin;$env:PATH"`.

## Pasta `Conver\` (fora do git)

Tem tudo o que vai junto no download e é usada também pelo `cargo run`/testes (achada via `CARGO_MANIFEST_DIR`):
- `bin\ffmpeg.exe` (7.1.1, gyan full, GPLv3), `bin\yt-dlp.exe`, `bin\onnxruntime.dll` (1.22.0 oficial da Microsoft),
  `bin\whisper\` (whisper-cli.exe, whisper-server.exe + DLLs do whisper.cpp 1.9.2),
  `bin\piper\` (Piper 2023.11.14-2 com espeak-ng-data e o próprio onnxruntime 1.14.1), `bin\sd\` (sd-cli.exe +
  DLLs Vulkan do stable-diffusion.cpp master-1050-58bb3c1)
- `modelos\silueta.onnx` (remover fundo), `modelos\realesr-general-x4v3.onnx` (ampliar) e `modelos\rnnoise-sh.rnnn`
  (remover ruído, pelo `arnndn` do ffmpeg)
- `conver-cli.exe` (copiado pelo `build.ps1` de `target\release`)
- Modelos grandes (Whisper, UVR, vozes do Piper, DreamShaper 8 LCM, LaMa, SigLIP, CLAP, Qwen) não vão no download: são baixados
  para `%APPDATA%\Conver\modelos` no primeiro uso ou pela tela de boas-vindas / Configurações (`models.rs`). O llama.cpp
  (`bin\llm`) também não vai: o `build.ps1` monta o pacote sem ele, e `llm::ensure_runtime` baixa o zip oficial para
  `%APPDATA%\Conver\ferramentas\llm`; a cópia em `Conver\bin\llm` serve só ao desenvolvimento e aos testes.

`tools::find_tool` / `tools::find_tool_file` procuram em `exe_dir\bin`, `exe_dir` e `CARGO_MANIFEST_DIR\Conver\bin`.
Se existir `portatil.txt` ao lado do exe, os dados vão para `dados\` em vez de `%APPDATA%\Conver` (`tools::app_dir`).

## Arquitetura

- `src/main.rs`: janela, menu lateral (`NAV`), `Config` (serde, salva em `config.json`) e tela de Configurações.
- Telas: `pages.rs` (imagem, `ImgTool`, `IMG_TOOLS`), `media_page.rs` (vídeo/áudio), `extras*.rs` (demais ferramentas).
- Lógica: `imaging.rs` (`ImageOp`, `process_and_save`), `video.rs`/`media*.rs` (FFmpeg como processo separado),
  `download.rs` (yt-dlp), `pdf.rs` (lopdf), `ocr.rs` (Windows.Media.Ocr), `bgremove.rs` (ort), `recorder.rs`,
  `info.rs`, `qr.rs`, `rename.rs`, `watch.rs`, `history.rs`, `notify.rs`.
- `job.rs`: trabalhos em segundo plano com progresso e cancelamento. `widgets.rs`/`theme.rs`: componentes e paleta
  (linho #e8ebe4, carvão #494947, cinábrio #f13030; tema claro e escuro).
- `integration.rs`: menu do botão direito (registro do usuário), verificação de atualizações (API do GitHub),
  instância única (TCP 127.0.0.1:47815, protocolo `CONVER/1`; `PathBuf` vazio = só focar a janela).
- `ops.rs`: **núcleo de todas as ferramentas** como operações com argumentos JSON e JSON Schema (nomes e descrições
  em inglês, para agentes). Usado pela linha de comando, pelo MCP e pelas predefinições. Ferramenta nova = função
  `t_*` + entrada em `TOOLS` (e a tela, se tiver).
- `cli.rs`: modo `--cli` do Conver.exe — linha de comando e servidor MCP (`mcp`: JSON-RPC por stdio, uma thread por
  chamada, progresso e cancelamento). `src/bin/conver-cli.rs` é um executável de console mínimo que repassa os
  argumentos e o terminal para `Conver.exe --cli` (o Conver.exe é de janela e o Windows não esperaria por ele).
- `updater.rs`: atualização de dentro do app. Instalado (tem `unins000.exe`): baixa o instalador, confere com o
  `-SHA256.txt` da release e roda `/VERYSILENT ... /RELANCAR=1` (o `[Code]` do `conver.iss` reabre o app). Portátil:
  baixa o zip, extrai com o `tar.exe` do Windows e roda o Conver.exe novo com `--aplicar-atualizacao`, que espera o
  antigo fechar e copia por cima sem tocar em `dados\`. Os nomes dos arquivos da release (`-instalador.exe`,
  `-portatil.zip`, `-SHA256.txt`) fazem parte do contrato: não mude no `build.ps1`.
- `presets.rs`: predefinições (ferramenta + argumentos) em `predefinicoes.json`. Telas novas em `extras4.rs`.
- Fluxos por nodes: `flow.rs` (formato, catálogo de tipos de node, validação e execução; cada node de ferramenta
  roda em `fluxos/execucoes/<execução>/<node>` e tudo o que ele criar ali passa adiante), `flows_page.rs` (editor:
  quadro, ajustes do node, execução), `ai_api.rs` (Anthropic ou compatível com OpenAI; chave protegida por DPAPI
  em `ia.json`). Os fluxos ficam em `fluxos/<nome>.json` e o MCP usa os mesmos arquivos (`flow_*` em `ops.rs`);
  a tela recarrega quando o arquivo muda por fora. Ferramenta nova em `ops::TOOLS` vira node sozinha.
- IA: `ai.rs` (ambiente ONNX compartilhado e download de modelos com SHA-256), `upscale.rs` (Real-ESRGAN em blocos),
  `separate.rs` (UVR MDX-Net com STFT própria via realfft), `transcribe.rs` (whisper-cli em `bin\whisper`; também o
  tempo de cada palavra, `word_timestamps`).
- IA 1.5: `captions.rs` (legendas: frases `Cue` editáveis, `Style` com predefinições, .ass com `\pos` e, se animada,
  uma linha por palavra; `render_preview` desenha um quadro com o próprio ffmpeg; tela em `captions_page.rs`,
  estilo salvo em `legendas.json`; op `video_captions`, alias `video_animated_captions`),
  `dictation.rs` (ditado ao vivo: sobe o `whisper-server` numa porta livre e manda trechos do microfone por HTTP),
  `tts.rs` (Piper como processo, `VOICES` com revisão fixa do Hugging Face), `imagegen.rs` (`sd-cli` com
  `--sampling-method lcm`, Vulkan), `inpaint.rs` (LaMa em 512×512 recortado em volta da máscara). Telas em `extras5.rs`.
- `classify.rs`: classificação local sem exemplos (SigLIP 2 base 224, ONNX da onnx-community: imagem em q4 — o int8
  usa ConvInteger, que o ort não roda na CPU —, texto em int8 e `tokenizer.json`; BPE do Gemma implementado ali).
  Probabilidade = softmax de cosseno × 112,66 − 16,77 entre as opções. Node `classify` em `flow.rs`: as saídas são as
  opções + `uncertain` (`flow::node_outputs`, que o editor e a validação usam); op `classify` (alias `image_classify`).
  `Classifier` escolhe o que olhar (`look_at`): imagem (SigLIP), som (`audioclass.rs`, CLAP com mel Slaney e BPE do
  RoBERTa próprios; opções em português passam por um dicionário de sons) ou texto (`llm.rs`).
- `models.rs`: catálogo dos modelos em pacotes (`Pack`: o que faz, quem usa, tamanho, baixar, apagar), finalidades
  (`Purpose`) que sugerem pacotes e a fila de downloads (`Downloads`). `welcome.rs`: boas-vindas na primeira vez
  (`Config.welcome_done`; quem já tinha `config.json` não vê); cenas de captura `boas_vindas` e `boas_vindas_modelos`.
- Interface: em árabe, urdu e persa o layout é espelhado (veja "A Regra do Espelho" no DESIGN.md: `widgets::down`,
  `fwd`, `back`, `vt`, `check`, `mirror`; nunca `Layout::left_to_right`/`right_to_left` direto). `widgets::segmented`
  vira menu suspenso quando não cabe. Botões e itens cheios usam `Palette::action` (#d42a24), não `accent`.
- `llm.rs`: llama-server (`bin\llm` ou baixado, llama.cpp b12121 Vulkan) com Qwen 3.5 2B GGUF, numa porta livre só durante o
  trabalho (cai para CPU se a GPU falhar); `classify` usa JSON Schema + logprobs; `translate` vai em blocos de 20.
  `translate.rs`: traduzir .srt e dublar (Piper `--json-input`, uma fala por arquivo, atempo até 1,5×).
- Leva 1.7: `faces.rs` (YuNet 640×640, decodificação como o FaceDetectorYN; vídeo por pipe rawvideo do ffmpeg),
  `watermark.rs` (ffmpeg drawtext/overlay; PDF com lopdf, ExtGState e páginas giradas), `pdf_tables.rs` (OCR do
  Windows → linhas/células/colunas → rust_xlsxwriter), `media::enhance_voice`, `triggers.rs` (pasta vigiada em thread
  no app; horário com `schtasks`, tarefa `Conver\Fluxo - <nome>` chamando `Conver.exe --cli flow_run`). Telas em
  `extras6.rs`. Fluxos: `Item.tag` (opção do classificador) e `Item.origin` (arquivo de entrada) seguem pelos nodes;
  cada execução grava `execucao.json` (histórico, `retry_failed`); node `rename`.
- Leva 1.8: `docscan.rs` (Escanear documento: maior área clara por Otsu, cantos por x±y, homografia 8×8 e limpeza
  dividindo pelo fundo; tela em `extras6.rs`, op `document_scan`). Fluxos: node `condition` (`flow::condition_passes`),
  ops `files_rename` e `audio_record`; no painel (`flows_page.rs`) `arg_editor` usa seletor segmentado/slider e
  `special_editor` (cor, arquivo, pasta, microfone); `arg_hidden` esconde ajustes que não valem; `node_results`
  mostra a saída da última execução (`execucao.json`); `import_flow` confere os tipos de node. Teste
  `flow_nodes_in_portuguese` exige rótulo, valor e ajuda em português para todo node. Captura: `CONVER_FLUXO_NODE`.
- `flow::run_tool`: com `music` vazio, o primeiro áudio que chega vira a música; ferramenta com `files` e `text` roda só com o texto.
- Leva 1.9: `imagegen.rs` com `Engine` (Rápido, SDXL Lightning, Z-Image Turbo; Z-Image precisa de `--flash-attn on` em
  8 GB) e `edit` (`EditMode`: instrução com FLUX.2 klein `-r`, pintar com `--mask`, variar com `--strength`; imagem e
  máscara redimensionadas para múltiplos de 16); tela `editpage.rs`, op `image_edit` (o argumento é `how`, não `mode`).
  `bgremove.rs`: `Refine` (precisão, grow, feather, antialias), `Strokes` e `Dot` (traços em proporção da imagem); tela
  `bgpage.rs` (etapa pesada numa thread, ajustes e pincel na hora). `kokoro.rs`: Kokoro 82M no `ort` + fonemas do
  `espeak-ng.dll` do Piper por FFI (`LoadLibraryW`, IPA com "^" e a troca do misaki); o sherpa-onnx foi descartado (a 2.0
  não tem português e estraga UTF-8 no argv do Windows). `tts::AnyVoice` une Piper e Kokoro (Kokoro primeiro).
  `Job::done_folder` aceita arquivo: o botão vira "Mostrar arquivo".
- Recorte: `bgremove::cut` junta tudo. `Detect` escolhe IA ou cor do fundo (`flat_background`: borda 97% igual); a máscara por
  cor (`color_mask`) tem o formato da da IA, e por isso precisão e borda valem nos dois. `Interior`/`fill_inside` fecham o
  que está dentro do contorno, atravessando vãos de 0,35% do lado; `clean_edge` tira o halo. `Detect::Nada` = só sai o que foi
  marcado. `segment.rs`: SlimSAM (`Strokes.cut`, "Remover objeto": um clique, sai sem preencher; o decodificador leva
  50 ms e o codificador guarda a última imagem). A LaMa continua em "Apagar e preencher".
- Cortar: `media::plan_cuts` decide as partes (`Cut`: manter ou tirar; o que é tirado sai de tudo; sem `together`, um arquivo por trecho
  para manter, mesmo sobrepostos), `media::cut` grava. `trim_page.rs`: linha do tempo; captura com `CONVER_CORTES=m:0:10-0:40;t:0:20-0:30`.
- `cut_preset.rs`: arquivo JSON de cortes (`cuts`, `output`, `precise`; campo desconhecido é erro de propósito). `<vídeo>.cortes.json` ao
  lado é lido sozinho (só esse nome: um `.json` genérico pode ser o info.json do yt-dlp). Op: `cuts_file` (caminho ou `auto`).
- `smartcut.rs`: corte Inteligente (`CutMode::Inteligente`): pontas recodificadas e miolo copiado, em MPEG-TS, emendados e conferidos nas
  emendas (`verify`); se falhar, `media::cut` refaz no Preciso e diz no resultado. Só H.264 8 bits sem rotação em MP4/MOV/MKV. Armadilhas:
  `-discard nokey` erra os tempos em até 2 quadros (serve só para a tela; para cortar use `-skip_frame nokey`); `-ss` em vídeo com quadros B
  recua 3/23 s, daí `SEEK_SLACK`; `-to` com `-c copy` para pelo dts, daí `packets_between` + `-frames:v`.
- Interface 2.0 (`ui2.rs`, o padrão): `Config.interface` (2 = nova, 1 = clássica; `CONVER_INTERFACE=1/2` força), `follow_system`
  e `recent`. Casca nova: barra lateral (`rail`), `Page::Home` (arquivos esperam em `State.files` até a escolha da ferramenta;
  `add_paths` na Home não roteia), busca central (`palette_ui`, `egui::Modal`) e Fila (`queue_ui`, com `job::all`: cada `Job::start`
  se registra com a ferramenta da tela, `job::set_origin`). `widgets::fluent()` muda o estilo de cabeçalho, botões, `segmented`,
  lista de arquivos e `action_bar` (`action_bar_fluent`); cores em `ui2::palette` (destaque e tema lidos do registro); ícones próprios
  em `ico.rs` (veja abaixo). Temas: `ui2::THEMES` e `theme_palette` (`Config.theme`;
  vazio = deduzido de `follow_system`/`dark`). Capturas: `home`, `home_busca`, `home_fila`; `CONVER_TEMA=<id>`, `CONVER_JANELA=1600x900`
  e `CONVER_FLUXO=vitrine` (fluxo grande em execução, `flow::showcase`, nunca gravado). Prints do README em `docs\`.
- Editor de vídeo (`Page::Video`, layout "prévia em primeiro lugar"): `vedit.rs` (projeto `.cvid`: faixa principal magnética
  `main` com `Clip` — trecho, velocidade, volume, cor `Color`, quadros-chave de zoom `Key`/`view_at`, transição de entrada que
  sobrepõe os clipes —, camadas `Item` com `Visual::Text` do motor do editor de fotos, imagens e vídeos, `AudioClip` com ducking,
  `Marker`; `split`, `remove_range`, `trim_clip`, `slice`, `History`), `vmedia.rs` (fila única em segundo plano: onda, miniaturas
  só dos quadros-chave e cópia leve 720p com quadro-chave a cada 0,5 s para vídeos >1080p ou com quadros-chave espaçados; tudo em
  `cacheideo`), `vplay.rs` (um ffmpeg por clipe mandando RGBA no tamanho da prévia; quadro parado por trabalhadores com o
  último pedido valendo; som pelo waveOut com o grafo de áudio da exportação, que é o relógio), `vexport.rs` (pedaços por clipe e
  por transição com `-ss` antes do `-i`, concat sem recodificar, passada final com camadas e áudio; só cortes de um H.264 vão pelo
  corte Inteligente; GPU testada uma vez em `gpu_encoder`), `vcompose.rs` (op `video_compose` / `video_project_info`), tela em
  `video_page.rs`. Zoom no ffmpeg: `scale` com `eval=frame` + `pad` + `crop`, a mesma conta de `VideoPage::placement`.
  Um clique na linha do tempo só escolhe: a agulha anda pela régua, pelo vazio, pelos marcadores e pelos pontos (`needle_to`, com o
  ímã `magnet`). `Sel::Cut(id)` = o corte antes do clipe `id` (botão entre dois clipes); mude transições por `Project::set_transition`
  (leva camadas e áudios junto). `Clip.free` = quadro posto à mão na prévia (sem limite nas bordas; `Clip::place` e o `overlay` em
  `vexport::clip_video` fazem a mesma conta); `Clip.animate` = o losango foi ligado (sem ele, um ponto só é o enquadramento parado):
  use `set_view`, `add_key` e `remove_key`. Num slider com casas fixas, passe o valor já arredondado e compare (ele arredonda ao
  desenhar). Testes com mouse e teclado simulados na tela de verdade: `tests_v24.rs` (`Rig`, sem janela).
  Efeitos e transições: `vfx.rs` desenha tudo em RGBA com medidas em proporção do quadro, e a prévia (`VideoPage::draw_fx`) e a
  exportação (`vexport::fx_piece`, quadros por pipe; só os trechos com efeito passam por ele) chamam as mesmas `apply` e `transition`:
  nada de `xfade`. `Project.effects` é a faixa de efeitos (muda só a faixa principal); ordem de desenho em `active`: movimento primeiro.
  Efeito novo = entrada em `FxKind`, `GROUPS`, `Effect::new` e `one`. A ida e volta RGB usa a matriz de cor do arquivo (`Matrix`).
  `vfx_sheets` salva folhas com todos em `%TEMP%` (`CONVER_FX_A`/`_B` = imagens); `vfx_speed` mede (meta: até 10 ms na prévia).
  Efeitos de som (`vfx::SOUNDS`, `FxKind::is_sound`): os mesmos blocos em `Project.effects`, com faixas (`lane`) próprias embaixo do vídeo;
  o som é feito em `vexport::sound_fx` no grafo do ffmpeg (prévia e exportação), só nos trechos dos blocos (`audio_piece` divide a entrada e
  cruza 8 ms nas emendas); `alt` = todo o som, não só a voz do vídeo. O `amix` ignora peso negativo: para subtrair, inverta com `pan`.
  `sound_samples` com `CONVER_SOM=<vídeo>` gera um .mp3 de cada em `%TEMP%\conver_sons`. Gaveta na captura: `efeitos_som`.
  Ajustes próprios de cada efeito: `FxKind::params` (`Param`: id, nome, intervalo, padrão, opções); o `Effect` guarda só os mexidos em
  `adjust` e lê com `e.v("id")`. Ajuste novo = entrada ali e uso em `vfx::one`/`vexport::sound_fx`; o painel, o arquivo e o
  `video_compose` (`adjust`) se viram sozinhos. Os testes `vfx_adjustments` e `editor_sound_adjustments` exigem que todo ajuste mude algo.
  No grafo de som, nada de `apad` sem `whole_dur`/`pad_dur` nem `anullsink`: o ffmpeg às vezes gira para sempre (`sound_never_hangs`).
  Legendas do editor: camadas de texto com nome `CAPTION`; `put_captions` troca todas, `load_subs` lê .srt/.vtt/.ass (também soltos na
  janela) e `subs_from_source` passa os tempos do vídeo original para a linha do tempo. Resultados da IA em fila (`ai_out`).
  Batidas: `beats.rs` (ataques do espectro → andamento por autocorrelação → caminho por programação dinâmica; `clear` baixo = sem ritmo).
  Ficam em `Project.beats` por mídia, em tempos do arquivo; `beat_marks` passa para a linha do tempo (áudio e clipes), `beat_snaps` dá ao
  ímã só quando há espaço entre elas, `fit_to_beats` leva os cortes (a música não anda) e `split_on_beats` divide. `beats_real` com
  `CONVER_MUSICAS=<a;b>` grava as músicas com cliques em `%TEMP%\conver_batidas`. Captura: `CONVER_VIDEO_BATIDAS=<bpm>`.
  Vários escolhidos: `picked()` (o principal `sel` e o `group`, que deixa de valer se `sel` mudar por fora); escolha por `choose`/`only`, arraste no
  vazio (`Drag::Box`), Ctrl, Shift ou Ctrl+A. Apagar, duplicar (`place`), copiar, dividir e mover (`GroupMove`, `move_clips`) valem para todos, e
  `group_inspector` copia para os outros do mesmo tipo os campos que o painel do principal mudou: campo novo no painel = pôr na lista `follow!`.
  Na linha do tempo, desenhe nas faixas com `painter` (já limitado a elas); `wide` alcança os ícones (agulha). Captura: `CONVER_VIDEO_SEL=varios|clipes`, `CONVER_VIDEO_PPS`.
  Centenas de cortes: clipes só divididos (`Project::follows`, `run_start`) usam um decodificador só na prévia (`clip_want`) e uma entrada
  de som só; a exportação os junta (`joined`). Nunca uma entrada do ffmpeg por clipe ou legenda sem limite: passa de 32 mil letras e o
  Windows recusa. `vexport::windows` divide no tempo (`MAX_INPUTS`): som por `Pcm`, camadas em `export`. Abrir processo só fora da thread da tela.
  Captura: `CONVER_VIDEO_DIVIDIR=1` com `CONVER_VIDEO_BATIDAS`.
  Captura: `CONVER_VIDEO_FX=magnifier,vignette` e `CONVER_VIDEO_TRANSICAO=whip` (nomes do `video_compose`).
  Resultado em vídeo de outra ferramenta: `widgets::OPEN_IN_VIDEO`. Captura: `video` com `CONVER_ARQUIVOS`,
  `CONVER_VIDEO_GAVETA`, `CONVER_VIDEO_SEL=clipe|corte`, `CONVER_VIDEO_ABA`, `CONVER_VIDEO_T`. Medição: `CONVER_VIDEO_BENCH=<vídeo>` nos testes ignorados de `tests_v23.rs`.
- Estilo A (Fluent denso, só na interface 2.0): `theme::apply_fluent` (controles de 26px preenchidos com `theme::control`,
  texto 13,5, cantos 4, seleção discreta em `accent_soft`, rolagem fina). Sliders por `widgets::Slider` (mesmos métodos do
  `egui::Slider`; troca as formas desenhadas pelo egui por trilho fino e botão com anel) e caixas por `widgets::check`
  (marcada = cheia no destaque); não use `egui::Slider`/`ui.checkbox` direto. `widgets::row` no painel estreito põe o
  rótulo na mesma linha quando cabe; o subtítulo da página vira o ⓘ ao lado do título; "+ Algo" em `primary`/`secondary`
  vira o ícone `mais` e o texto. `theme::current()` dá a paleta a quem não a recebe.
- Ícones (`ico.rs`): conjunto próprio em SVG no estilo contorno fino do Windows 11 (grade 24, traço 1,5, pontas redondas),
  desenhados pelo tiny-skia no tamanho exato da tela, em cache e tingidos na cor pedida. Use pelo nome:
  `ico::text(painter, pos, align, "nome", tamanho, cor)`, `ico::img("nome", tamanho)` (em `Button::image`, `ui.add`,
  `menu_image_button`), `ico::button`, `ico::labeled`. Ícone novo = entrada em `ICONS` (caminho SVG e as formas `c r F D R G`);
  `glyph_name` só traduz glifos antigos. Não use a fonte de ícones do Windows nem símbolos de texto (× ↔ ▶) como ícone.
  O teste `icons_render_all` desenha todos e salva a folha em `%TEMP%\conver_icones.png`.
- Otimizar o PC (só Windows; `ui2::offered` esconde fora dele), tela `optimize_page.rs` com abas Monitor, Modo foco, Liberar espaço e
  Clean Windows (captura: `CONVER_OTIMIZAR=monitor|foco|espaco|clean`). `sysmon.rs`: contadores PDH por `PdhAddEnglishCounterW` (não
  dependem do idioma), RAM/VRAM/CPU/GPU por programa, amostrador vivo enquanto alguém chama `want`, sessões gravadas em
  `otimizar/sessoes`. Minimonitor: viewport adiada (`viewports`, chamada a cada quadro em `main.update`). `winsys.rs`: o que pede
  administrador vai como lista de `Act` para `Conver.exe --otimizar-admin <pedido.json>` (runas), que grava `.resultado.json`;
  `elevated_hold` fica esperando o arquivo de parada (ou o app morrer) e religa os serviços. `focus.rs`: Modo foco (fecha com WM_CLOSE,
  "Fechar à força" só por botão, plano de energia, pausa WSearch/wuauserv/UsoSvc, prioridade alta reaplicada a cada 3 s, esvazia a
  memória em espera); estado em `otimizar/foco.json` para desfazer depois de um fechamento. `cleanwin.rs`: catálogo (`defs`) por nível
  (`Safe` marcado; `Depends` marcado conforme o que detecta), `PROTECTED` nunca é tocado (Hyper-V, WSL, rede, som, Defender…), backup do
  estado original em `otimizar/clean_backup.json` e ponto de restauração antes; `reverted` avisa na abertura se o Windows religou algo.
  `space.rs`: caches, compilações de projetos (`find_builds`), lixeira, instantâneos do emulador e `compact_wsl`. Nada apaga sem `picker::confirm`.
- `paste.rs`: Ctrl+V e botão Colar. O egui engole o Ctrl+V sem texto (nem `Event::Key` chega), por isso `main::handle_paste` olha a
  tecla com `GetKeyState`. Prints vão para Imagens\Conver\Prints e entram por `add_paths`, como arquivos soltos.
- `media_extra::adjust_video` (`VideoAdjust`): cor e desfoque do vídeo inteiro por filtros do ffmpeg, com os mesmos intervalos e `Filter` de `image_adjust`; tela em `extras6.rs`, op `video_adjust`.
- Leva 2.1 (telas em `extras7.rs`, `run_simple` para as de um botão só): `media::cut_silence` (silencedetect + select/aselect),
  `reframe.rs` (vertical: rostos do YuNet a 5 qps, `camera_path` com zona morta, recentraliza e pula na troca de cena; crop por
  `sendcmd`), `highlights.rs` (Whisper com tempo por palavra → janelas de 90 frases → IA local ou da API com JSON Schema →
  `<vídeo>.cortes.json`), `restore.rs` (GFPGAN 1.4 alinhado pelos 5 pontos do YuNet, `FaceBox.landmarks`; DDColor em Lab, vem
  num zip extraído pelo `tar.exe`; `image::resize` corta f32 em 0..1, por isso o ab é deslocado), `icons.rs` (.ico e pacote
  favicon), `cloud.rs` (pastas do OneDrive/Google Drive/Dropbox e webhook; nodes `cloud` e `webhook` em `flow.rs`), `sfx.rs`
  (som ao soltar, WAV gerado e `PlaySoundW`, `Config.drop_sound`). `download::Kind::{Subtitles, Thumbnail}` usam
  `--skip-download`. `ai_api::PRESETS`, `url_problem` e `list_models` (Testar conexão). `ui2::tool_icon`: nome do ícone de cada tela.
- `subdl.rs`: "Só a legenda" como o DownSub. `list` (yt-dlp `-J`) → `Track` (`Source`: do autor, automática `-orig`, tradução; nome
  nativo pelo `Windows.Globalization.Language`), `pick` (padrão: o idioma falado; tradução só se pedida), `fetch` direto da URL com
  nova tentativa no 429. A automática vem em json3 e é remontada pelas palavras (`regroup`); .vtt/.srt de outros sites passam por
  `tidy` (tira as linhas que "rolam"). `download::ytdlp_command` tem o básico de todo pedido. Captura: `CONVER_LEGENDA=<link>`.
- `pdf_extra.rs`: comprimir, senha (AES-128: o leitor de PDF do Windows não abre o AES-256 gerado pelo lopdf),
  PDF → imagens e OCR (os dois pelo `Windows.Data.Pdf`). `screenrec.rs`: gravação de tela (gdigrab).
- Testes: `src/tests*.rs` (`tests_v11.rs` = remover fundo e idiomas; `tests_v12.rs` = PDF, IA, tela, núcleo/MCP;
  `tests_v16.rs` = ferramentas da 1.5; `tests_v17.rs` = classificar; `tests_v18.rs` = leva 1.7; os dois usam imagens de exemplo em
  `CONVER_CLASSIFY_IMGS`). Transcrição, separação, ditado, voz, gerar imagem, apagar objeto e legendas
  animadas são `#[ignore]` (baixam modelos): rode com `--include-ignored`. O teste `integrations`
  falha se o Conver estiver aberto (a porta da instância única fica ocupada). Com placa AMD, o processo de teste
  termina com 0xC0000005 depois de `pdf_tools` (o driver `atidxx64.dll`, usado pela API de PDF do Windows, quebra ao
  ser descarregado): julgue pela linha `test result`. O app e a CLI evitam isso com `tools::exit_now`.

## Idiomas (i18n)

- O texto em português escrito no código **é a chave**. Todo texto que aparece na tela passa por `i18n::tr(...)`.
- `i18n/keys.txt` lista as chaves; cada `i18n/<código>.txt` tem linhas `número|tradução` alinhadas com ela,
  embutidas no exe via `include_str!`. 20 idiomas em `i18n::LANGS`.
- `cli.rs` e `presets.rs` ficam fora da extração; de `ops.rs` só entram os títulos das ferramentas (2º texto do `tool!`).
  Trechos entre `// i18n: fora` e `// i18n: dentro` também ficam fora (descrições para agentes, textos enviados à IA).
- Ao adicionar ou mudar textos: `python i18n/extrair.py` (reaproveita as traduções existentes), depois traduzir as
  linhas novas nos 19 arquivos e rodar o teste `i18n_files`, que aponta o que falta.
- `tr()` também traduz mensagens montadas (moldes com `{}`, prefixos ✔ ✖ ⚠, separadores `"   "`, `" • "`, `": "`),
  deixando nomes de arquivo e números como estão.
- Árabe, urdu e persa: `reshape_line` + `unicode-bidi` (ordem visual, parênteses espelhados). Fontes CJK vêm do
  Windows (`theme.rs`).
- `widgets::fix_rtl_lines` (registrada com as fontes) troca a ordem das linhas dos textos quebrados nesses três idiomas, no fim de cada
  quadro. A Yu Gothic (japonês) tem outra linha de base: o `tweak` dela em `install_fonts` (teste `cjk_fonts_are_centered`).
- Palavra de tela minúscula e sem acento não é extraída: escreva com maiúscula ou ponha em `WORDS` no `extrair.py`.

## Armadilhas conhecidas

- **Não edite arquivos-fonte com PowerShell** (`Set-Content`/`Get-Content -Raw` estragam UTF-8). Use as ferramentas
  de edição ou Python com `encoding='utf-8'`. Em Python, use strings raw para caminhos com `\` (ex.: `Conver\bin`
  vira backspace).
- egui 0.31: `Margin` é i8, `CornerRadius` é u8, `rect_stroke` precisa de `StrokeKind`.
- `ort` usa `load-dynamic`: `bgremove::model()` precisa rodar **antes** de criar qualquer tensor, senão o Windows
  carrega o `onnxruntime.dll` antigo do System32 ("does not export OrtGetApiBase"). O link estático falha com o
  VS local (LNK1120).
- `widgets.rs`: o `egui::Label::new(text).truncate()` da lista de arquivos não deve receber `tr()`.
- Nome temporário sempre com `tools::temp_tag()` (pid + contador + tempo): dois trabalhos ao mesmo tempo não podem dividir arquivo.
- Processos filhos morrem com o app (`tools::kill_children_on_exit`, Job Object; o `conver-cli` tem a sua cópia). O que deve
  sobreviver (Explorer, instalador da atualização) abre com `tools::spawn_free`.
- Nunca apague o destino antes de terminar: a exportação do editor grava em `<nome>.conver-parcial.<ext>` e só troca no fim, e recusa
  gravar por cima de uma mídia do projeto. JSON de configuração (fluxos, predefinições, projetos de foto) grava `.tmp` + rename.
- Recuperação dos editores: o `recuperar.cvid` vira `recuperar_pendente.cvid` no primeiro uso, e só some por Recuperar/Descartar.
  Pergunta de sim/não: `picker::confirm`. Fechar o app com trabalho ou edição sem salvar pergunta antes (`main::close_warning`).
- Emenda de pedaços com o concat do ffmpeg: `-reinit_filter 0` na entrada e todos os pedaços com `-color_range tv` (uma foto JPG
  sai em faixa "pc" e a reconfiguração dos filtros no meio travava o ffmpeg).
- `extrair.py` extrai todo `tr("…")` literal, mesmo minúsculo e sem acento.
- O teste `recorder_devices` grava de verdade; sem microfone com som ele só verifica a detecção de silêncio.
- Não tire capturas de tela nem simule cliques com o usuário usando o PC (já houve cliques no navegador dele).
- Para revisar o visual sem cliques, use o modo de captura da compilação de depuração (`src/captura.rs`):
  `CONVER_CAPTURA=<pasta>` + `CONVER_CENAS=img_resize:claro:pt,v_compress:escuro:ar` (+ `CONVER_ARQUIVOS`,
  `CONVER_BUSCA`) e rode `target\debug\conver.exe`. Ele abre cada tela, salva a captura da própria janela e fecha,
  sem salvar a configuração e sem passar pela instância única.

## Release

1. Subir `version` no `Cargo.toml` (o `build.ps1` e o instalador leem dali) e atualizar `CHANGELOG.md` e `README.md`.
   Numeração: atualização pequena (uma configuração, um bug corrigido, um recurso modesto, sem muitas ferramentas
   novas nem mudanças de interface) sobe só o último número (1.2.0 → 1.2.1 → 1.2.2); levas maiores sobem o do
   meio (1.2 → 1.3).
2. Rodar os testes e o `build.ps1` (Inno Setup 6 em `installer\conver.iss`); conferir o conteúdo do zip. No WSL, `bash build-linux.sh`
   e acrescentar a soma do `-linux.tar.gz` ao `-SHA256.txt` (o `updater` do Linux confere por ela).
3. Commit (mensagem por arquivo, `git commit -F`) e push em `main`.
4. `gh release create vX.Y.Z dist\Conver-X.Y.Z-instalador.exe dist\Conver-X.Y.Z-portatil.zip dist\Conver-X.Y.Z-linux.tar.gz dist\Conver-X.Y.Z-SHA256.txt --title "Conver X.Y.Z" --notes-file <notas>`
   (`gh` fica em `C:\Program Files\GitHub CLI\gh.exe`).
5. Componentes de terceiros novos vão para `THIRD-PARTY.md` e `licenses\` (copiados para `Conver\licencas`).
