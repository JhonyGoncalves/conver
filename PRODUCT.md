# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

> Nota: o Conver não é um site. É um app nativo de desktop para Windows 10/11 (64 bits), em Rust com egui 0.31
> (modo imediato, sem HTML/CSS). "web" está aqui só porque o esquema não tem um valor para desktop; as convenções
> esperadas são as de um programa de Windows (janela, menu lateral, arrastar e soltar, atalhos de teclado, menu do
> botão direito do Explorer), não as de um navegador.

## Users

**Principal: criador de conteúdo.** Edita e exporta mídia com frequência (Reels/TikTok/Shorts, cortes, legendas,
remover fundo, comprimir para uma plataforma, baixar referências) e quer agilidade sem abrir um editor pesado.
Conhece o básico de formatos e quer escolher o resultado.

Também usam o app, em segundo plano: pessoas leigas com uma tarefa pontual (juntar PDF, mandar vídeo no WhatsApp) e
usuários avançados/agentes de IA que automatizam pela linha de comando e pelo MCP. As telas servem primeiro o criador.

## Product Purpose

Conversor universal para Windows: imagens, vídeo, áudio, PDF, downloads, OCR, IA (remover fundo, ampliar, transcrever,
separar voz) num só programa, rápido e sem anúncios. Sucesso numa tela de ferramenta é **controle total**: as opções
que mudam o resultado ficam visíveis e ajustáveis, para a pessoa chegar no arquivo exato que precisa.

## Positioning

- **Tudo num só app:** mais de 40 ferramentas de imagem, vídeo, áudio, PDF e download sem trocar de programa nem de site.
- **Automação de verdade:** cada ferramenta existe também como operação com argumentos JSON (`ops.rs`), usada pela
  linha de comando (`conver-cli`), pelo servidor MCP (agentes de IA) e pelas predefinições. O que a tela faz, um
  script ou agente também faz.

Também verdadeiros, mas não o centro do posicionamento: roda no próprio computador (sem telemetria; a IA é local),
gratuito e de código aberto (MIT), sem marca d'água nem limite.

## Operating Context

- Entrada por arrastar arquivos para a janela ou para o ícone, "Abrir com Conver" no botão direito do Explorer,
  colar print (OCR), links (downloads) e pasta vigiada.
- Navegação por menu lateral com seções (Imagem, Vídeo, Áudio, PDF, Download, Ferramentas) e busca de ferramentas
  (Ctrl+F) com sinônimos.
- Trabalhos longos rodam em segundo plano com progresso e cancelamento; aviso com som e notificação do Windows ao terminar.
- Predefinições salvam ferramenta + opções ("WhatsApp até 16 MB") para reuso com um clique.
- Atualização de dentro do app (instalado ou portátil).

## Capabilities and Constraints

- Ferramentas por seção: veja `README.md` ("O que o Conver faz") e `TOOLS` em `src/ops.rs` (fonte da verdade).
- FFmpeg, yt-dlp, onnxruntime e whisper.cpp vão junto; modelos grandes (Whisper, UVR) são baixados no primeiro uso.
- Interface em egui 0.31: tema claro e escuro; componentes próprios em `src/widgets.rs` e paleta em `src/theme.rs`.
- 20 idiomas. Todo texto da tela passa por `i18n::tr()` com o português como chave; árabe, urdu e persa são da direita
  para a esquerda; fontes CJK vêm do Windows. Textos novos precisam ser traduzidos nos 19 arquivos de `i18n/`.
- Código, comentários, interface e commits em português; nomes e descrições das operações (CLI/MCP) em inglês.
- Distribuição: instalador (sem administrador) e portátil (zip, dados ao lado do exe). Sem assinatura digital paga
  (SmartScreen avisa).

## Brand Commitments

- Nome: **Conver**. Logo em `assets/logo.png` (e ícone do app).
- Tom: português direto e simples, sem jargão desnecessário ("Tirar senha", "Remover fundo").
- Sem anúncios. Apoio voluntário por Pix (QR no README).

## Evidence on Hand

- Capturas reais: `docs/ocr.png`, `docs/configuracoes.png`.
- Repositório público e releases: https://github.com/JhonyGoncalves/conver
- Não há depoimentos, números de usuários ou imprensa; não inventar.

## Product Principles

1. **Controle à vista.** As opções que mudam o resultado aparecem na tela da ferramenta; padrões bons, mas nada escondido
   que o criador precise ajustar.
2. **Uma ferramenta, três portas.** Tela, CLI e MCP fazem a mesma coisa com as mesmas opções; uma tela nova nasce
   junto da operação em `ops.rs`.
3. **Ache pelo que quer fazer.** Nomes e busca falam a língua da tarefa ("cortar", "tirar fundo"), não a do codec.
4. **Rápido no fluxo do Windows.** Arrastar, botão direito, colar, atalhos e trabalho em segundo plano valem mais
   que assistentes de várias etapas.
5. **Funciona em 20 idiomas.** Nenhum texto fixo fora do `tr()`, layouts que aguentam textos mais longos e escrita
   da direita para a esquerda.

## Accessibility & Inclusion

- 20 idiomas, incluindo escrita da direita para a esquerda (árabe, urdu, persa) e CJK.
- Tema claro e escuro.
- Nenhum padrão formal (WCAG etc.) foi definido ainda.
