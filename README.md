<p align="center">
  <img src="assets/logo.png" width="96" alt="Logo do Conver">
</p>

<h1 align="center">Conver</h1>

<p align="center">
  <b>Conversor e editor para Windows</b> — editor de vídeo e de imagens, conversão de imagem, vídeo, áudio e PDF,
  downloads e IA rodando no próprio PC.
  Gratuito, sem anúncios e sem telemetria.
</p>

<p align="center">
  <a href="https://github.com/JhonyGoncalves/conver/releases/latest"><b>⬇ Baixar a versão mais recente</b></a>
  &nbsp;•&nbsp;
  <a href="#apoie-o-projeto">💚 Apoiar com Pix</a>
</p>

## Novo na 2.5.1: otimizar o PC

Para quem trabalha com o PC no limite (jogos, compilações, vídeo):

- **Monitor** de RAM, VRAM, CPU, GPU e disco, com o uso de cada programa, um minimonitor por cima das janelas e gravação de sessão
  com os picos.
- **Modo foco:** fecha os programas que você escolher, usa o plano de alto desempenho, pausa a indexação e o Windows Update e dá
  prioridade alta ao seu editor ou jogo. Ao desligar, os ajustes do Windows voltam ao que eram.
- **Liberar espaço:** caches, compilações antigas de projetos, instantâneos do emulador Android e o disco do WSL.
- **Clean Windows:** desliga serviços e telemetria que quase ninguém usa, com ponto de restauração e "Restaurar tudo".

## Novo na 2.5: editor de vídeo

![Editor de vídeo com quatro clipes, transições, música com as batidas marcadas e um texto animado](docs/editor-video.jpg)

Monte o vídeo inteiro sem sair do Conver:

- **Linha do tempo magnética:** clipes, imagens, textos e músicas. Divida, apare e mude velocidade, volume e cor de cada clipe, e
  escolha vários de uma vez (Ctrl, Shift ou arrastando uma caixa) para mexer em todos juntos.
- **Zoom e enquadramento animados**, com quadros-chave, para dar ritmo a vídeos de uma câmera só.
- **Efeitos e transições** com ajustes próprios: zoom rápido, tremida, lupa, escurecer o resto, seta, círculo, barras de cinema,
  VHS, falha digital e mais. Efeitos de som: eco, caverna, voz de robô, telefone, rádio antigo, megafone.
- **Música no ritmo:** o Conver acha as batidas, encaixa os cortes nelas ou divide o vídeo em cada uma, e abaixa a música
  sozinho quando alguém fala.
- **Legendas:** transcreve a fala e gera legendas com estilos prontos, editáveis frase por frase.
- **Automático:** cortar silêncios e achar os melhores momentos dentro do projeto.
- **Feito para vídeos longos:** podcasts de horas com centenas de cortes continuam leves. A prévia toca com som em tempo real,
  a exportação usa a placa de vídeo, e o projeto é salvo sozinho e recuperado se o PC desligar.

| | |
|---|---|
| ![Efeitos Escurecer o resto e Barras de cinema na prévia, com os ajustes do efeito ao lado](docs/editor-video-efeitos.jpg) | ![Legendas geradas pela transcrição, com a lista de frases e os estilos prontos](docs/editor-video-legendas.jpg) |
| **Efeitos** com área ajustável na própria prévia | **Legendas** da transcrição, editáveis |

## Novo na 2.5: editor de imagens

![Editor de imagens com texto, seta e círculo em camadas sobre uma foto](docs/editor-imagens.jpg)

Para miniaturas, posts e prints explicados:

- **Camadas** com grupos, mesclagem, opacidade, máscaras e máscara de recorte.
- **Texto** com palavras na cor de destaque, sombra, contorno e brilho; **formas e setas**; pincel, borracha, retoque, balde,
  degradê e conta-gotas.
- **Seleção** por retângulo, laço que gruda na borda ou **objeto com IA** (um clique na pessoa); **remover fundo** de uma camada.
- **Curva de tons** e ajustes de cor; cortar e mudar o tamanho da tela; trazer um **quadro de vídeo** como camada.
- **Modelos** prontos ou salvos por você e **exportação em vários tamanhos** de uma vez (YouTube, Instagram, Stories…).

## Como funciona

Solte, cole (Ctrl+V) ou escolha arquivos na tela inicial: aparecem só as ferramentas que servem para eles. **Ctrl+K**
acha qualquer ferramenta pelo nome ou pelo que você quer fazer ("tirar fundo", "aparar"). A **Fila** mostra as tarefas
de todas as ferramentas, e dá para começar várias ao mesmo tempo.

## Ferramentas

![Tela inicial do Conver com uma foto e um vídeo soltos e as ferramentas que servem para eles](docs/inicio.png)

**Imagem**

| Ferramenta | O que faz |
|---|---|
| Editor de imagens | Camadas, texto, formas, seleção com IA, ajustes, modelos e vários tamanhos (veja acima) |
| Remover fundo | Recorte com IA em fotos; em logos e desenhos, pela cor do fundo, mantendo o interior. Precisão, borda, pincel para manter ou tirar e remover um objeto com um clique |
| Apagar objeto | Pinte uma pessoa, texto ou marca d'água e a IA preenche com o fundo |
| Gerar imagem | Imagem a partir de uma descrição, na placa de vídeo, sem limite (DreamShaper, SDXL Lightning ou Z-Image Turbo) |
| Editar imagem | Escreva o que mudar ("deixe de noite"), pinte uma área e diga o que pôr ali, ou crie variações |
| Ampliar com IA | 2× ou 4× sem borrar (Real-ESRGAN) |
| Restaurar foto | Recupera rostos borrados ou gastos em fotos antigas (GFPGAN) |
| Colorir foto | Dá cor a fotos em preto e branco (DDColor) |
| Desfocar rostos | Desfoque, pixelado ou tarja, em fotos e vídeos |
| Texto de imagem (OCR) | Lê o texto de prints e fotos, sem internet |
| Escanear documento | Foto de papel vira documento reto e limpo, em imagem ou PDF |
| Ícones e favicon | `.ico` com todos os tamanhos do Windows ou o pacote completo de ícones para um site |
| Básicas | Redimensionar, comprimir, converter (PNG, JPG, WEBP, BMP, GIF, TIFF, ICO), girar e recortar, ajustes de cor, remover metadados, imagens → PDF |

**Vídeo**

| Ferramenta | O que faz |
|---|---|
| Editor de vídeo | Linha do tempo com clipes, textos, músicas, efeitos, transições, batidas e legendas (veja acima) |
| Cortar trecho | Vários trechos para manter ou tirar, um dentro do outro, numa linha do tempo. Modo Inteligente: corte exato sem regravar o vídeo inteiro. Os cortes podem vir de um arquivo JSON |
| Cortar silêncios | Tira as pausas da fala sozinho (jump cut) |
| Melhores momentos | A IA ouve vídeos longos e escolhe os trechos para virar cortes, com título |
| Vertical automático | Vídeo deitado vira 9:16 seguindo o rosto de quem fala |
| Legendas | Transcreve a fala (Whisper) e grava legendas paradas ou animadas palavra por palavra, com estilos prontos |
| Traduzir e dublar | Traduz as legendas com IA local e gera a dublagem com vozes naturais, no tempo da legenda |
| Gravar a tela | Tela inteira, monitor, janela ou área, com microfone e pausa |
| Básicas | Converter, comprimir (por nível ou tamanho final), juntar, velocidade, girar e recortar para 9:16 / 1:1 / 4:5, cor e desfoque, vídeo → GIF, queimar legenda, música de fundo, tirar áudio ou extrair frames |

**Áudio**

| Ferramenta | O que faz |
|---|---|
| Transcrever | Fala → texto e legendas (.txt, .srt, .vtt), em dezenas de idiomas, sem internet |
| Ditado ao vivo | O texto aparece enquanto você fala |
| Texto para voz | Narração com vozes naturais (Kokoro e Piper) |
| Separar voz e instrumental | Karaokê ou só a voz, com IA |
| Melhorar voz / Remover ruído | Som de podcast num clique; tira chiado e barulho de fundo, também em vídeos |
| Básicas | Gravador, converter (MP3, WAV, FLAC, OGG, M4A, OPUS), cortar, juntar, normalizar e comprimir |

**PDF:** juntar, dividir, organizar páginas com miniaturas, comprimir, PDF → imagens, senha (pôr e tirar), PDF
pesquisável (OCR) e tabelas para Excel, inclusive de PDFs escaneados.

**Downloads:** YouTube, TikTok, Instagram, X, SoundCloud e centenas de outros sites ([yt-dlp](https://github.com/yt-dlp/yt-dlp)),
em MP4 ou MP3, com playlists, legenda e capa. Também baixa só a capa, ou só a legenda, no idioma original ou em outro que o vídeo tenha (SRT, TXT ou VTT, sem as linhas repetidas das automáticas).

**Automação:** fluxos por nodes (abaixo), pasta vigiada, predefinições, renomear em lote, marca d'água em lote,
linha de comando e servidor MCP para agentes de IA.

## Veja em ação

**Um fluxo de automação rodando:** episódios de podcast entram, são cortados pelo `.cortes.json` de cada um, têm a voz
melhorada, viram vídeos verticais com legenda animada e logo, comprimidos até 50 MB. Em paralelo, cada um é transcrito,
dublado em inglês e ganha título e descrição escritos pela IA.

![Fluxo com 14 nodes no meio de uma execução](docs/fluxo.png)

| | |
|---|---|
| ![Remover fundo de um desenho de contorno, mantendo o interior](docs/remover-fundo.png) | ![Cortar trecho com três trechos na linha do tempo, um deles dentro de outro](docs/cortar.png) |
| **Remover fundo** (tema Ametista) | **Cortar trecho** com corte dentro de corte (tema Meia-noite) |
| ![Busca central com Ctrl+K](docs/busca.png) | ![Os nove temas nas Configurações](docs/temas.png) |
| **Busca central** (Ctrl+K) | **Temas:** igual ao Windows, claro, escuro e mais seis |

## Download

| Arquivo | Para quem |
|---|---|
| `Conver-x.y.z-instalador.exe` | Instala no seu usuário (sem administrador), cria atalhos e pode pôr **"Abrir com Conver"** no botão direito |
| `Conver-x.y.z-portatil.zip` | Não instala nada: extraia e abra o `Conver.exe`. As configurações ficam na própria pasta |

Windows 10 ou 11, 64 bits. FFmpeg, yt-dlp e o modelo de remover fundo já vêm junto. Os modelos de IA maiores são
baixados só quando você usa a ferramenta (ou pelas Configurações), com a assinatura conferida.

> **SmartScreen:** sem assinatura digital paga, o Windows pode avisar "O Windows protegeu o computador". Clique em
> **Mais informações → Executar assim mesmo**. Cada release publica o SHA-256 dos arquivos.

O Conver se atualiza sozinho com um clique e está em 20 idiomas.

## Fluxos de automação

Ligue nodes num quadro: o resultado de um vai para o próximo. Toda ferramenta do Conver vira node, e há nodes de:

- **IA: instrução** — descrever, resumir, traduzir, escrever títulos; a resposta segue como texto ou vira arquivo
- **IA: avaliar** — manda cada arquivo para "sim" ou "não" conforme um critério
- **IA local: classificar** — sem internet: separa imagens, sons e textos por opções que você escreve
- **Condição** — por orientação, duração, tamanho, páginas ou se tem som
- **Renomear com padrão** — `{opção}_{data}_{n}`
- **Chamar webhook** — avisa n8n, Zapier, Make ou Discord, com os dados ou com os arquivos
- **Enviar para a nuvem** — copia para a pasta do OneDrive, Google Drive ou Dropbox

Os nodes de IA usam a API que você configurar (Claude ou qualquer API compatível com a da OpenAI: DeepSeek, OpenRouter, Groq, Gemini, Ollama, LM Studio).
Um fluxo pode rodar sozinho quando chega arquivo numa pasta ou num horário, guarda o histórico e repete só o que falhou.

## Cortes por arquivo JSON

Em **Cortar trecho**, solte um JSON junto com o vídeo, use **Ler arquivo de cortes** ou deixe `<nome do vídeo>.cortes.json`
ao lado dele:

```json
{
  "output": "separate",
  "mode": "smart",
  "cuts": [
    { "start": "0:10", "end": "1:00" },
    { "start": "0:20", "end": "0:30", "action": "remove" },
    { "start": "2:00", "end": "3:30" }
  ]
}
```

`start` é obrigatório; sem `end`, vai até o fim. `action`: `keep` (padrão) ou `remove`. `output`: `together` ou
`separate`. `mode`: `fast`, `smart` ou `precise`. Tempos em segundos ou como `1:30`.

## Linha de comando e agentes de IA (MCP)

Tudo funciona sem abrir a janela, pelo `conver-cli.exe`:

```powershell
conver-cli list                                        # todas as ferramentas
conver-cli help video_compress                         # opções de uma ferramenta
conver-cli video_compress aula.mp4 --target_mb 50 --resolution 720p
conver-cli media_trim podcast.mp4 --cuts_file auto --cut_mode smart
conver-cli flow_run --name "Meu fluxo" fotos\*
```

Agentes compatíveis com MCP (Claude Desktop, Claude Code, Cursor, VS Code…) usam as mais de 50 ferramentas, criam e
rodam fluxos e montam vídeos com o editor (`video_compose`: clipes, textos, músicas, efeitos e transições num JSON, com
projeto `.cvid` que abre no editor). O caminho certo e um botão para copiar ficam em Configurações → Automação:

```json
{ "mcpServers": { "conver": { "command": "C:\\Users\\voce\\AppData\\Local\\Programs\\Conver\\conver-cli.exe", "args": ["mcp"] } } }
```

## Privacidade

Tudo roda no seu computador. O Conver só acessa a internet nos downloads, para atualizar o yt-dlp, para baixar um modelo
de IA na primeira vez que ele é usado, nos nodes de IA que usam a API que você configurou e, se ligado, para ver se há
versão nova. Não há telemetria. Use os downloads só para conteúdos que você tem direito de baixar.

## Compilar

Rust + [egui](https://github.com/emilk/egui). As ferramentas externas (FFmpeg, yt-dlp, ONNX Runtime, whisper.cpp, Piper,
stable-diffusion.cpp) e os modelos embutidos vão em `Conver\bin` e `Conver\modelos`; as versões estão em
[THIRD-PARTY.md](THIRD-PARTY.md).

```powershell
winget install Rustlang.Rustup Gyan.FFmpeg JRSoftware.InnoSetup
cargo run --release                                    # rodar
cargo test --release -- --test-threads 1               # testes
powershell -ExecutionPolicy Bypass -File build.ps1     # portátil e instalador em dist\
```

## Apoie o projeto

O Conver é gratuito, sem anúncios e sem telemetria. Se ele te ajudou, aceito doações de qualquer valor por **Pix**:

<p align="center">
  <img src="docs/qrcode-pix.png" width="220" alt="QR Code Pix para doação">
</p>

Uma ⭐ no repositório, relatos de problemas e sugestões nas [issues](https://github.com/JhonyGoncalves/conver/issues)
também ajudam muito.

## Licença

Código sob a [licença MIT](LICENSE). Os downloads incluem o FFmpeg (GPL v3), o yt-dlp (Unlicense), o ONNX Runtime (MIT),
o whisper.cpp (MIT), o Piper (MIT, com o espeak-ng sob GPL v3), o stable-diffusion.cpp (MIT) e os modelos silueta
(MIT/Apache 2.0), Real-ESRGAN (BSD-3) e RNNoise como componentes separados — veja [THIRD-PARTY.md](THIRD-PARTY.md).
