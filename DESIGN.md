---
name: Conver
description: Conversor universal para Windows — bancada de edição calma, com o material do usuário no centro.
colors:
  cinnabar: "#f13030"
  action: "#d42a24"
  linen: "#e8ebe4"
  charcoal: "#494947"
  white: "#ffffff"
  light-sidebar: "#dce0d7"
  light-card: "#f5f6f2"
  light-input: "#ffffff"
  light-border: "#ccd0c6"
  light-muted: "#61625d"
  light-accent-soft: "#f6d3cf"
  light-ok: "#267a34"
  dark-bg: "#2c2c2b"
  dark-sidebar: "#242423"
  dark-card: "#383836"
  dark-input: "#494947"
  dark-border: "#52524f"
  dark-muted: "#b8bbb3"
  dark-accent-soft: "#5a2e2c"
  dark-ok: "#8fd18a"
typography:
  heading:
    fontFamily: "Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "26px"
    fontWeight: 600
  brand:
    fontFamily: "Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "24px"
    fontWeight: 600
  body:
    fontFamily: "Segoe UI, sans-serif"
    fontSize: "14.5px"
    fontWeight: 400
  button-primary:
    fontFamily: "Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "15px"
    fontWeight: 600
  hint:
    fontFamily: "Segoe UI, sans-serif"
    fontSize: "12.5px"
    fontWeight: 400
  small:
    fontFamily: "Segoe UI, sans-serif"
    fontSize: "12px"
    fontWeight: 400
  section-label:
    fontFamily: "Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "11.5px"
    fontWeight: 600
  mono:
    fontFamily: "monospace"
    fontSize: "13px"
    fontWeight: 400
rounded:
  control: "5px"
  segment: "6px"
  button: "8px"
  segmented: "9px"
  panel: "10px"
  card: "12px"
spacing:
  hairline: "2px"
  xs: "4px"
  sm: "8px"
  md: "14px"
  lg: "20px"
  xl: "26px"
components:
  button-primary:
    backgroundColor: "{colors.action}"
    textColor: "{colors.white}"
    typography: "{typography.button-primary}"
    rounded: "{rounded.button}"
    height: "38px"
    width: "150px"
  button-primary-disabled:
    backgroundColor: "{colors.light-border}"
    textColor: "{colors.light-muted}"
    rounded: "{rounded.button}"
    height: "38px"
  button-secondary:
    backgroundColor: "transparent"
    textColor: "{colors.charcoal}"
    typography: "{typography.body}"
    rounded: "{rounded.button}"
    padding: "6px 12px"
    height: "32px"
  segmented-track:
    backgroundColor: "{colors.light-input}"
    rounded: "{rounded.segmented}"
    padding: "3px"
  segmented-option-selected:
    backgroundColor: "{colors.light-accent-soft}"
    textColor: "{colors.charcoal}"
    typography: "{typography.button-primary}"
    rounded: "{rounded.segment}"
    height: "28px"
  card:
    backgroundColor: "{colors.light-card}"
    rounded: "{rounded.card}"
    padding: "14px"
  input:
    backgroundColor: "{colors.light-input}"
    textColor: "{colors.charcoal}"
    rounded: "{rounded.control}"
    height: "30px"
  nav-item:
    backgroundColor: "transparent"
    textColor: "{colors.charcoal}"
    typography: "{typography.body}"
    rounded: "{rounded.button}"
    height: "31px"
  nav-item-selected:
    backgroundColor: "{colors.action}"
    textColor: "{colors.white}"
    rounded: "{rounded.button}"
    height: "31px"
  nav-item-hover:
    backgroundColor: "{colors.light-card}"
  file-row-selected:
    backgroundColor: "{colors.light-accent-soft}"
    rounded: "{rounded.button}"
    height: "52px"
  ext-tag:
    backgroundColor: "{colors.action}"
    textColor: "{colors.white}"
    rounded: "{rounded.segment}"
    size: "42px 28px"
  progress-bar:
    backgroundColor: "{colors.cinnabar}"
    rounded: "{rounded.control}"
    height: "10px"
  purpose-tile:
    backgroundColor: "{colors.light-card}"
    textColor: "{colors.charcoal}"
    rounded: "{rounded.card}"
    height: "74px"
  purpose-tile-selected:
    backgroundColor: "{colors.light-accent-soft}"
    textColor: "{colors.charcoal}"
    rounded: "{rounded.card}"
    height: "74px"
  update-banner:
    backgroundColor: "{colors.light-accent-soft}"
    textColor: "{colors.charcoal}"
    rounded: "{rounded.panel}"
    padding: "8px 14px"
---

# Design System: Conver

<!-- Fonte da verdade: src/theme.rs (Palette, apply) e src/widgets.rs. Os tokens "light-*"/"dark-*" são os dois
     lados do mesmo papel em Palette::new(dark). App nativo em egui 0.31: os valores são pontos lógicos, não CSS. -->

## Overview

**Creative North Star: "A Bancada de Edição"**

O Conver é uma bancada de trabalho com alma de ilha de edição. As superfícies são neutras e quietas, linho no
claro e carvão no escuro, para que o material do usuário fique no centro: arquivos, miniaturas, prévias,
duração, resolução. Em volta dele ficam os controles de produção, todos à vista, em linhas rótulo/controle
alinhadas, como os painéis de um editor. O cinábrio (#f13030) é o único som alto: marca onde você está (a
ferramenta ativa no menu) e o que vai acontecer (o botão de ação e a barra de progresso).

Os componentes são mínimos e técnicos. Bordas de 1px, sem sombras, cantos levemente arredondados, tipografia do
próprio Windows (Segoe UI) e densidade de ferramenta. Uma tela de ferramenta é uma janela de trabalho, não uma
página de marketing: nada de ilustração, gradiente ou ornamento. A personalidade fica na precisão dos detalhes: a
etiqueta vermelha com a extensão do arquivo, a área de soltar tracejada e o "×" que só aparece quando você chega
perto.

O mesmo desenho vale para 20 idiomas (incluindo árabe, urdu e persa, da direita para a esquerda, e CJK). Os
layouts precisam aguentar textos 30–40% mais longos que o português.

**Key Characteristics:**
- Neutros quentes e acinzentados (linho/carvão) e um único acento, o cinábrio.
- Plano: profundidade só por camadas de tom (fundo → menu lateral → cartão → campo), nunca por sombra.
- Controle à vista: todas as opções em linhas rótulo/controle dentro de cartões.
- Uma ação primária por tela, sempre no canto direito da barra de ação.
- Segoe UI com Semibold para hierarquia; sem fontes extras.
- Tema claro e escuro com os mesmos papéis.

## Colors

Neutros de linho e carvão levemente esverdeados, sob um único vermelho cinábrio que só aparece onde há escolha ou ação.

### Primary
- **Cinábrio** (`cinnabar`): o acento único, igual nos dois temas. É usado na barra de progresso, na borda de
  hover/foco dos campos, nos links, na borda da área de soltar, nas linhas de erro do log e no nome "Conver" no menu.
- **Cinábrio de ação** (`action`, #d42a24): o mesmo vermelho um tom mais fundo, só para superfícies cheias com
  texto branco: botão primário, item ativo do menu, etiqueta de extensão de arquivo, seleção de texto e marcas
  ligadas. O branco sobre ele tem 5,0:1 (sobre o cinábrio puro, 4,0:1).
- **Cinábrio suave** (`light-accent-soft` / `dark-accent-soft`): o acento diluído, para estados de seleção que não
  são ação. É usado na opção escolhida do seletor segmentado, no arquivo selecionado da lista, nos cartões
  marcados das boas-vindas, no hover da área de soltar, no fundo do aviso de atualização e no fundo do widget ativo.

### Neutral
- **Linho** (`linen`): o fundo da área de trabalho no tema claro e a cor do texto no escuro.
- **Carvão** (`charcoal`): a cor do texto no tema claro e o fundo dos campos no escuro.
- **Menu lateral** (`light-sidebar` / `dark-sidebar`): um degrau mais fundo que o fundo, para separar a navegação
  sem precisar de linha.
- **Cartão** (`light-card` / `dark-card`): um degrau acima do fundo. É a superfície dos grupos de opções, da
  lista de arquivos e do log.
- **Campo** (`light-input` / `dark-input`): branco no claro e carvão no escuro. É usado em entradas, menus
  suspensos, trilho do seletor segmentado e caixa da pasta de saída.
- **Borda** (`light-border` / `dark-border`): o fio de 1px de cartões, campos e botões secundários. Também é o fundo
  do botão primário desabilitado.
- **Texto apagado** (`light-muted` / `dark-muted`): usado em subtítulos, dicas, rótulos de seção, metadados de
  arquivo, status e placeholder.
- **Concluído** (`light-ok` / `dark-ok`): só nas linhas de sucesso (✔) do log.

### Named Rules
**A Regra do Contraste.** Texto apagado, dicas e placeholder têm no mínimo 4.5:1 contra o fundo, o menu lateral, o
cartão e o campo nos dois temas. Antes de mudar um neutro, confira a razão de contraste.

**A Regra da Voz Única.** O cinábrio é o único acento. Ele marca a posição (menu) ou a ação (botão primário,
progresso), nunca decora. Não crie um segundo acento colorido: estados de sucesso usam o verde `ok` só em texto.
A exceção é o medidor de nível do gravador (`widgets::level_meter`): verde para nível bom, apagado para baixo e
cinábrio para alto ou estourado. O estouro aparece só pela cor, sem luz nem aviso extra.

**A Regra dos Dois Lados.** Toda cor nova nasce como papel em `Palette` com um valor claro e um escuro. Nunca use
`Color32` fixo numa tela; a exceção é o branco sobre o cinábrio (`on_accent`) e o quadriculado de transparência.

## Typography

**Display Font:** Segoe UI Semibold (família "bold", com Segoe UI e a fonte padrão do egui como reserva)
**Body Font:** Segoe UI (com Arial para as formas árabes e Microsoft YaHei, Yu Gothic e Malgun Gothic para as escritas
CJK; a fonte do idioma escolhido vem primeiro, porque os ideogramas existem nas três e misturá-las desalinha kanji e kana)
**Label/Mono Font:** monoespaçada padrão do egui, só para código e valores técnicos

**Character:** é a voz nativa do Windows. Duas espessuras (regular e semibold) e tamanhos próximos fazem a
hierarquia; a cor (texto e texto apagado) faz o resto.

### Hierarchy
- **Heading** (semibold, 26px): título da tela da ferramenta, um por tela, seguido do subtítulo em corpo apagado.
- **Brand** (semibold, 24px, cinábrio): só o nome "Conver" no topo do menu.
- **Body** (regular, 14.5px): rótulos, itens do menu, botões secundários, valores.
- **Button primary** (semibold, 15px): o texto do botão de ação.
- **Hint** (regular, 12.5px, apagado): explicações abaixo de controles.
- **Small** (regular, 12px, apagado): metadados de arquivo (resolução, duração, tamanho) e o subtítulo da marca.
- **Section label** (semibold, 11.5px, apagado, em maiúsculas no texto): IMAGEM, VÍDEO, ÁUDIO… no menu.

### Named Rules
**A Regra Sem Fonte Extra.** Só fontes do Windows. Não embuta fontes de display; a hierarquia vem da espessura,
do tamanho e da cor.

## Layout

A janela tem um menu lateral fixo de 232px (margens de 14px nas laterais e 16px em cima e embaixo) e uma área
de trabalho com rolagem vertical (margens de 26px nas laterais e 20px em cima e embaixo).

- **Menu lateral:** logo com o nome no topo, busca, seções com rótulo apagado, itens de 31px com 2px entre eles e,
  no rodapé fixo, Histórico e Configurações. O menu rola sozinho até a ferramenta aberta.
- **Tela de ferramenta:**
  1. aviso de atualização (quando houver);
  2. título e subtítulo;
  3. cartões: a lista de arquivos (com miniaturas ou etiquetas de extensão) e, ao lado ou abaixo, um cartão de
     opções em linhas rótulo/controle, com a coluna de rótulos fixa em 150px;
  4. "Salvar em";
  5. barra de ação: status em cima, depois a barra de progresso, que ocupa o espaço restante, e os botões
     no fim da linha (primário na ponta, Cancelar e Abrir pasta ao lado; à direita, ou à esquerda nos idiomas
     espelhados);
  6. log, logo abaixo.
- **Ritmo:** 8px entre itens, 4px de respiro interno, 14px de margem dentro dos cartões, controles de 30px de
  altura e botões com 12×6px de preenchimento.
- **Densidade:** é a de uma ferramenta. Prefira mais opções visíveis num cartão a assistentes de várias etapas.
- **Boas-vindas:** a única tela sem o menu lateral, só na primeira abertura. Coluna central de até 780px, título e
  subtítulo, e então os cartões de finalidade em duas colunas (10px entre eles) ou o cartão com as linhas de modelo;
  "Pular"/"Voltar" no começo da linha de botões e o primário no fim.

### Named Rules
**A Regra da Linha de Controle.** Toda opção é uma linha "rótulo: controle" (`widgets::row`, rótulo de 150px), para
que os controles de uma tela fiquem alinhados numa coluna, como num painel de editor.

**A Regra do Espelho.** Em árabe, urdu e persa o layout inteiro é espelhado: menu à direita, rótulos à direita
dos controles, primeira opção do seletor à direita, ação principal à esquerda. As colunas usam `widgets::down()`
(`top_down(Align::Max)` nesses idiomas), e o egui já faz os `ui.horizontal` dentro delas correrem da direita para a
esquerda. Layouts explícitos usam `widgets::fwd` (no sentido da leitura), `widgets::back` (a partir do fim),
`widgets::vt` (coluna) e `widgets::check` (caixa do lado certo do texto); o que é desenhado à mão passa por
`widgets::mirror`. Sobreposições dentro de um desenho (como as barras do quadro dos fluxos) usam `ui.new_child`,
que não empurra o cursor do layout. Nunca use `Layout::left_to_right` / `right_to_left` direto numa tela.

## Elevation & Depth

Sem sombras. A profundidade vem de camadas de tom: menu lateral (o mais fundo), fundo, cartão e campo (o mais
próximo), com fios de borda de 1px separando as superfícies. O único elemento sobreposto é a camada de "Solte para
adicionar", que cobre a janela com o fundo a 92% e uma borda cinábrio de 3px.

### Named Rules
**A Regra Plana.** Nenhuma sombra, brilho ou desfoque. Para destacar algo, suba um degrau de tom ou use o cinábrio suave.

## Shapes

Cantos levemente arredondados, crescendo com o tamanho da superfície:
- campos e widgets nativos: 5px;
- opções do seletor e etiquetas: 6px;
- botões, itens do menu e linhas de arquivo: 8px;
- trilho do seletor: 9px;
- log e aviso: 10px;
- cartões: 12px.

Bordas sempre de 1px. A área de soltar vazia usa borda tracejada (traços de 8px com 6px de espaço, 1.5px de espessura).

## Components

### Buttons
Mínimos e técnicos: um bloco cheio para a ação e o resto em contorno.
- **Shape:** cantos de 8px.
- **Primary:** cinábrio de ação com texto branco semibold de 15px, no mínimo 150×38px. Desabilitado, fica com a cor da
  borda e texto apagado, sem cursor de mão. Só um por tela, na barra de ação.
- **Secondary:** fundo transparente, borda de 1px e texto no corpo, com 32px de altura (Adicionar, Limpar,
  Escolher…, Cancelar, Abrir pasta).
- **Hover:** os campos e widgets nativos ganham borda cinábrio; os botões próprios mostram o cursor de mão.

### Checkbox
- **Style:** caixa nativa do egui de 16px com cantos quadrados (`icon_width` 16, interno 10).
- **Direção:** sempre por `widgets::check`, que põe a caixa no começo da leitura (à direita do texto em árabe, urdu e
  persa) e deixa o texto clicável.

### Segmented control
- **Style:** trilho na cor de campo, com borda de 1px, cantos de 9px e 3px de margem. As opções têm 28px de
  altura, cantos de 6px e 2px entre elas.
- **State:** a opção selecionada fica em cinábrio suave com texto semibold na cor do corpo; as outras ficam
  transparentes. O vermelho cheio fica para a ação, então uma tela com vários seletores não compete com o botão
  primário. Ele substitui botões de opção quando há de 2 a 5 escolhas.
- **Overflow:** quando as opções não cabem na largura (muitas opções ou textos longos em outro idioma), o mesmo
  `widgets::segmented` vira um menu suspenso.

### Cards / Containers
- **Corner Style:** 12px.
- **Background:** cartão (um degrau acima do fundo).
- **Shadow Strategy:** nenhuma (veja a Regra Plana).
- **Border:** 1px na cor de borda.
- **Internal Padding:** 14px, ocupando a largura disponível.

### Inputs / Fields
- **Style:** fundo de campo, borda de 1px, cantos de 5px e 30px de altura. Todo campo de uma linha usa
  `.margin(widgets::FIELD_MARGIN)` (8×6px) para ter a mesma altura dos botões e menus.
- **Focus / Hover:** a borda fica cinábrio.
- **Placeholder:** texto apagado.

### Navigation
- **Style:** itens de 31px e texto de 14.5px a 14px da borda (do começo da leitura), sob rótulos de seção semibold de
  11.5px apagados.
- **States:** sem destaque em repouso; o hover recebe o fundo de cartão; o selecionado fica cheio de cinábrio de ação
  com texto branco.
- **Busca:** fica acima das seções, com Ctrl+F para focar. Ela filtra itens e esconde as seções vazias.
- **Indicador:** " ●" depois do nome quando a ferramenta está trabalhando em segundo plano (gravando ou vigiando).
- **Downloads:** enquanto modelos de IA baixam, uma linha apagada de 12px ("Baixando modelos de IA… 34%") e uma barra
  cinábrio de 4px ficam acima de Configurações; um clique leva até lá.

### File list (signature)
É o centro da bancada.
- **Vazia:** área de soltar com fundo de campo, borda tracejada, seta "⬇" cinábrio de 30px, "Arraste arquivos para
  cá" em semibold de 16px e "ou clique para selecionar" em apagado. No hover, o fundo fica cinábrio suave e a
  borda fica cinábrio.
- **Linhas de 52px:**
  - Miniatura de 40×40px sobre fundo de campo e cantos de 6px ou, sem miniatura, etiqueta em cinábrio de ação de
    42×28px com a extensão em semibold de 11px.
  - Nome em 14px e, embaixo, metadados em 12px apagados ("1920×1080  •  2.3 MB").
  - O hover recebe o fundo de campo e a linha selecionada fica cinábrio suave.
  - O "×" de remover só aparece no hover ou na seleção e fica cheio de cinábrio de ação quando apontado.
  - Nos idiomas espelhados, etiqueta, texto e "×" trocam de lado (`widgets::mirror`).

### Action bar (signature)
- **Composição:** status apagado em cima e, embaixo, a barra de progresso de 10px (cinábrio, cantos de 5px)
  ocupando o espaço até os botões alinhados à direita. Parada em 0, a barra mostra só o trilho, sem preenchimento.
- **Log:** fica num painel de cartão de 10px, com até 120px de altura, preso ao fim. As linhas têm 13px: verde para
  ✔, cinábrio para ✖ e apagado para informação.

### Flow editor (Automação)
- **Quadro:** fundo linho/carvão (`bg`) com grade de pontos na cor de borda, cantos de 12px, arrastar para mover e
  rolar para aproximar (0,3× a 1,8×). "+ Adicionar node" abre a lista de tipos com busca; "Ajustar" mostra tudo.
- **Node:** cartão de 210px com cantos de 10px, cabeçalho com a categoria (9,5px, apagada) e o nome (semibold
  13,5px), resumo dos ajustes em apagado e a situação da última execução embaixo (✔ verde, ✖ cinábrio, barra de
  progresso cinábrio de 3px enquanto roda). Os nodes de IA têm o cabeçalho em cinábrio suave. Escolhido: borda
  cinábrio de 2px.
- **Portas:** círculos de 6px (fundo de cartão, borda apagada de 2px), entrada à esquerda e saídas à direita; os
  nodes que separam têm duas saídas rotuladas "sim" (verde) e "não" (cinábrio). Ligações são curvas de 2px apagadas,
  cinábrio quando escolhidas ou sendo puxadas.
- **Ajustes:** painel de 300px à direita com os argumentos gerados do esquema da ferramenta (lista, sim/não, número,
  texto, lista de textos), cada um com "↺" para voltar ao padrão.

### Purpose tile (boas-vindas)
- **Style:** cartão de 74px de altura com cantos de 12px, título semibold de 15px e exemplos em 12.5px apagados,
  alinhados pelo começo da leitura; marca quadrada de 18px (cantos de 5px) no fim da linha de cima.
- **States:** desligado, fundo de cartão e borda de 1px (apagada no hover); ligado, fundo cinábrio suave, borda
  cinábrio de 1.5px e marca cheia de cinábrio de ação com o visto branco desenhado.

### Model row (Modelos de IA)
- **Composição:** nome do pacote em semibold e, embaixo, onde ele é usado em 12.5px apagado; no fim da linha, o estado
  ("✔ Baixado • 78 MB" em verde, "Baixando… 34%" com barra de 6px, "Na fila" apagado ou o tamanho apagado) e um
  botão secundário (Baixar / Apagar, com confirmação na própria linha). Nas boas-vindas, uma caixa de seleção abre a
  linha no lugar do botão. Linhas separadas por um fio.

### Update banner
- **Style:** fundo cinábrio suave, borda cinábrio de 1px, cantos de 10px e 14×8px de margem.
- **Content:** texto semibold, link "O que mudou" e, à direita, o botão de ação e "Agora não".

## Do's and Don'ts

### Do:
- **Do** tire toda cor de `Palette` (`p.accent`, `p.muted`…) para funcionar nos dois temas.
- **Do** use `widgets::card`, `row`, `segmented`, `check`, `primary`, `secondary`, `hint`, `file_list`, `OutDir` e
  `action_bar` em vez de recriar estilos numa tela.
- **Do** mostre caminhos de pasta numa caixa de campo só de leitura (como o "Salvar em"), nunca como texto solto.
- **Do** deixe toda opção que muda o resultado visível numa linha rótulo/controle, com uma dica apagada quando o
  efeito não for óbvio.
- **Do** passe todo texto da tela por `i18n::tr()` e teste a tela com um idioma de textos longos (alemão) e um da
  direita para a esquerda (árabe).
- **Do** mostre os metadados técnicos do arquivo (resolução, duração, tamanho) em texto pequeno e apagado, junto do nome.

### Don't:
- **Don't** use sombras, gradientes, desfoque ou ilustrações (veja a Regra Plana).
- **Don't** introduza um segundo acento colorido nem use o cinábrio como decoração.
- **Don't** ponha mais de um botão primário cinábrio por tela.
- **Don't** pinte uma opção escolhida (seletor, filtro, aba) de vermelho cheio: escolha é cinábrio suave, ação é cheio.
- **Don't** baixe modelos de IA sem a pessoa ver o tamanho antes (dica sob a ferramenta, boas-vindas ou Configurações).
- **Don't** embuta fontes que não sejam do Windows.
- **Don't** esconda opções que mudam o resultado atrás de "Avançado" ou de assistentes de várias etapas.
- **Don't** passe `tr()` no `Label::truncate()` da lista de arquivos (nomes de arquivo não se traduzem).
