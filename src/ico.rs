//! Ícones do Conver: um conjunto próprio em SVG, no estilo "contorno fino" do Windows 11 (grade de 24, traço de
//! 1,5, pontas e cantos redondos). Cada ícone é desenhado pelo tiny-skia no tamanho exato da tela (nítido em
//! qualquer escala), guardado numa textura branca e pintado na cor pedida (o mesmo ícone serve para claro, escuro,
//! desativado e destaque).
//!
//! Formato de cada ícone: elementos separados por `|`. Um caminho SVG (traço), ou:
//! `c cx cy r` círculo, `r x y w h raio` retângulo, `F <caminho>` caminho cheio, `D cx cy r` ponto cheio,
//! `R x y w h raio` retângulo cheio, `G` engrenagem.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use eframe::egui::{self, Align2, Color32, Pos2, Rect, Ui, vec2};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// Todos os ícones (nome, desenho).
pub const ICONS: &[(&str, &str)] = &[
    // --- navegação e app
    ("inicio", "M3.5 10.5 12 3.5l8.5 7V20a.5.5 0 0 1-.5.5h-5.5v-6h-5v6H4a.5.5 0 0 1-.5-.5z"),
    ("buscar", "c 10.5 10.5 6.5|M15.5 15.5 20.5 20.5"),
    ("reticencias", "D 5.5 12 1.6|D 12 12 1.6|D 18.5 12 1.6"),
    ("apps", "r 4 4 6.5 6.5 1.5|r 13.5 4 6.5 6.5 1.5|r 4 13.5 6.5 6.5 1.5|r 13.5 13.5 6.5 6.5 1.5"),
    ("fila", "M4 6.5h16M4 12h16M4 17.5h9|M16.5 15v5l4-2.5z"),
    ("historico", "M3.5 12a8.5 8.5 0 1 0 2.5-6|M3.5 4v4.5H8|M12 7.5V12l3 2"),
    ("ajustes", "G|c 12 12 3"),
    ("enviar", "M12 15V4M7.5 8.5 12 4l4.5 4.5|M4.5 14.5V19a1 1 0 0 0 1 1h13a1 1 0 0 0 1-1v-4.5"),
    ("fechar", "M6.5 6.5l11 11M17.5 6.5l-11 11"),
    ("ok", "M5 12.5l4.5 4.5L19 7"),
    ("erro", "c 12 12 8.5|M12 7.5v5.5|D 12 16.3 1"),
    ("info", "c 12 12 8.5|M12 11v5.5|D 12 7.8 1"),
    ("editor", "r 3.5 4.5 13 13 2|M3.5 14.5l3.5-3.5 3 3 2-2 4.5 4.5|M13.5 21l.8-3 5.7-5.7 2.2 2.2-5.7 5.7z"),
    ("video", "r 2.5 6 13 12 2|M15.5 10.5l6-3.5v10l-6-3.5z"),
    ("mais_acoes", "D 5.5 12 1.4|D 12 12 1.4|D 18.5 12 1.4"),
    ("mais", "M12 5v14M5 12h14"),
    ("menos", "M5 12h14"),
    ("seta_cima", "M12 19V5M6 11l6-6 6 6"),
    ("seta_baixo", "M12 5v14M6 13l6 6 6-6"),
    ("chevron_baixo", "M6 9l6 6 6-6"),
    ("chevron_cima", "M6 15l6-6 6 6"),
    ("chevron_direita", "M9 6l6 6-6 6"),
    ("chevron_esquerda", "M15 6l-6 6 6 6"),
    ("apagar", "M4.5 6.5h15M9.5 6.5V4h5v2.5|M6.5 6.5l1 13.5h9l1-13.5|M10 10.5v6M14 10.5v6"),
    ("colar", "r 5 4.5 14 16.5 2|r 8.5 2.5 7 4 1|M8.5 11.5h7M8.5 15h5"),
    ("copiar", "r 8 8 12.5 12.5 2|M16 8V5.5a2 2 0 0 0-2-2H5.5a2 2 0 0 0-2 2V14a2 2 0 0 0 2 2H8"),
    ("pasta", "M3 6.5A1.5 1.5 0 0 1 4.5 5H9l2 2.5h8.5A1.5 1.5 0 0 1 21 9v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18z"),
    ("pasta_abrir", "M3 18V6.5A1.5 1.5 0 0 1 4.5 5H9l2 2.5h6.5A1.5 1.5 0 0 1 19 9v1.5|M3 18l2.6-6.5a1.5 1.5 0 0 1 1.4-1h13a1 1 0 0 1 .9 1.4L18.5 18.6a1.5 1.5 0 0 1-1.4.9H4.5A1.5 1.5 0 0 1 3 18z"),
    ("agrupar", "M3 6.5A1.5 1.5 0 0 1 4.5 5H9l2 2.5h8.5A1.5 1.5 0 0 1 21 9v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18z|M12 10.5v6M9 13.5h6"),
    ("mostrar_arquivo", "M3 6.5A1.5 1.5 0 0 1 4.5 5H9l2 2.5h8.5A1.5 1.5 0 0 1 21 9v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18z|M10 16l4.5-4.5M10.5 11.5h4v4"),
    ("limpar", "c 12 12 8.5|M9 9l6 6M15 9l-6 6"),
    ("estrela", "M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8L3.5 9.7l5.9-.9z"),
    ("estrela_cheia", "F M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8L3.5 9.7l5.9-.9z"),
    ("cadeado", "r 5 10.5 14 10 2|M8 10.5V8a4 4 0 0 1 8 0v2.5|D 12 15.5 1.2"),
    ("cadeado_aberto", "r 5 10.5 14 10 2|M8 10.5V8a4 4 0 0 1 7.7-1.5|D 12 15.5 1.2"),
    ("olho", "M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z|c 12 12 3"),
    ("zoom_mais", "c 10.5 10.5 6.5|M15.5 15.5 20.5 20.5|M10.5 7.5v6M7.5 10.5h6"),
    ("zoom_menos", "c 10.5 10.5 6.5|M15.5 15.5 20.5 20.5|M7.5 10.5h6"),
    ("camera", "M3.5 8.5a2 2 0 0 1 2-2h2.3l1.5-2h5.4l1.5 2h2.3a2 2 0 0 1 2 2V18a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z|c 12 12.5 3.5"),
    ("microfone", "r 9 3 6 11 3|M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M9 21h6"),
    ("gravar", "c 12 12 8.5|D 12 12 4"),
    ("tocar", "F M7.5 5.2v13.6a.6.6 0 0 0 .9.5L19.2 12.5a.6.6 0 0 0 0-1L8.4 4.7a.6.6 0 0 0-.9.5z"),
    ("pausar", "R 6 5 4 14 1.2|R 14 5 4 14 1.2"),
    ("pular_inicio", "M6 5v14|F M18 5.6v12.8a.5.5 0 0 1-.8.4L8.6 12.4a.5.5 0 0 1 0-.8l8.6-6.4a.5.5 0 0 1 .8.4z"),
    ("desfazer", "M9 14 4 9l5-5|M4 9h10.5a5.5 5.5 0 0 1 0 11H11"),
    ("refazer", "M15 14l5-5-5-5|M20 9H9.5a5.5 5.5 0 0 0 0 11H13"),
    ("recortar", "M6.5 2.5v15h15M2.5 6.5h15v15"),
    ("girar", "M19.5 12a7.5 7.5 0 1 1-2.2-5.3|M19.5 3.5v4.5H15"),
    ("girar_esquerda", "M4.5 12a7.5 7.5 0 1 0 2.2-5.3|M4.5 3.5v4.5H9"),
    ("espelhar_h", "M12 3v18|M9 7 3.5 17H9z|M15 7l5.5 10H15z"),
    ("espelhar_v", "M3 12h18|M7 9h10L12 3.5z|M7 15h10l-5 5.5z"),
    ("texto", "M5 5.5h14M12 5.5v13M9 18.5h6"),
    ("audio", "M9 17.5V5.5l10-2v12|c 6.5 17.5 2.5|c 16.5 15.5 2.5"),
    ("falas", "M4 4.5h16a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1h-9l-4.5 3.5v-3.5H4a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1z|M7 9h10M7 12.5h6"),
    ("transicoes", "r 2.5 6 11 12 1.5|r 10.5 6 11 12 1.5"),
    ("efeitos", "M4 20L14.5 9.5|M12.5 7.5l4 4|M18.5 2.5v4|M16.5 4.5h4|M7.5 3.5v3|M6 5h3|M20 13.5v3|M18.5 15h3"),
    ("eco", "c 5.5 12 1.8|M10 8a6.5 6.5 0 0 1 0 8|M14 5.5a11 11 0 0 1 0 13|M18 3.2a15.5 15.5 0 0 1 0 17.6"),
    ("salao", "M3.5 9.5L12 4l8.5 5.5z|M5.5 9.5V19|M10 9.5V19|M14 9.5V19|M18.5 9.5V19|M3 19.5h18"),
    ("caverna", "M2.5 19.5C3.5 10 6.5 4.5 12 4.5s8.5 5.5 9.5 15z|M8.5 19.5c0-4.2 1.2-6.8 3.5-6.8s3.5 2.6 3.5 6.8"),
    ("porta", "r 6.5 3.5 11 17 1|c 14.6 12.2 .7|M3.5 20.5h17"),
    ("agua", "M2.5 7.5c1.6-1.8 3.2-1.8 4.8 0s3.1 1.8 4.7 0 3.1-1.8 4.7 0 3.2 1.8 4.8 0|M2.5 12.5c1.6-1.8 3.2-1.8 4.8 0s3.1 1.8 4.7 0 3.1-1.8 4.7 0 3.2 1.8 4.8 0|M2.5 17.5c1.6-1.8 3.2-1.8 4.8 0s3.1 1.8 4.7 0 3.1-1.8 4.7 0 3.2 1.8 4.8 0"),
    ("voz_grave", "r 5.5 3 5.5 10.5 2.75|M3 11a5.25 5.25 0 0 0 10.5 0|M8.25 16.3v4.2|M18.5 6v11.5|M15.7 14.7l2.8 2.8 2.8-2.8"),
    ("voz_fina", "r 5.5 3 5.5 10.5 2.75|M3 11a5.25 5.25 0 0 0 10.5 0|M8.25 16.3v4.2|M18.5 6v11.5|M15.7 8.8L18.5 6l2.8 2.8"),
    ("robo", "r 4.5 8 15 11.5 2.5|M12 8V5|c 12 3.8 1|c 9 12.8 1.1|c 15 12.8 1.1|M9.5 16.4h5|M2.3 12v3.5|M21.7 12v3.5"),
    ("telefone", "M6.3 3.5h2.9l1.5 4.2-2 1.6a11.5 11.5 0 0 0 6 6l1.6-2 4.2 1.5v2.9c0 1.6-1.3 2.8-2.9 2.8C10.2 20.1 3.9 13.8 3.5 6.4c0-1.6 1.2-2.9 2.8-2.9z"),
    ("radio", "r 3 8.5 18 11.5 2|M6 8.5l11.5-5|c 8.3 14.2 2.6|M14 12.3h4.3|M14 16.1h4.3"),
    ("megafone", "M3.5 10v4.2l3.5.4L17.5 19V5L7 9.6z|M7.5 14.7l1.1 5h2.6l-.9-3.8|M20.5 10v4"),
    ("ia", "M11 3.5l1.9 5.1L18 10.5l-5.1 1.9L11 17.5l-1.9-5.1L4 10.5l5.1-1.9z|M18.5 15.5l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8z"),
    ("marcador", "M5.5 21V4|M5.5 4.5h11l-2.2 4 2.2 4H5.5z"),
    ("midia", "r 6.5 3.5 14 11 2|M3.5 7.5v11a2 2 0 0 0 2 2h11|M6.5 12l3.5-3 3 2.5 2-1.5 5.5 4.5"),
    ("imagem", "r 3.5 4.5 17 15 2|c 9 9.5 1.6|M3.5 16.5l5-4.5 4 3.5 2.5-2 5.5 4.5"),
    ("enquadrar", "M3.5 8V5.5a2 2 0 0 1 2-2H8M16 3.5h2.5a2 2 0 0 1 2 2V8M20.5 16v2.5a2 2 0 0 1-2 2H16M8 20.5H5.5a2 2 0 0 1-2-2V16|c 12 12 3"),
    ("dividir", "c 6.5 6.5 2.8|c 6.5 17.5 2.8|M8.6 8.3 20 18M8.6 15.7 20 6"),
    ("cortar_antes", "M13 3.5v17|M17 7h3.5v10H17|M9.5 12h-7M5.5 8.8 2.3 12l3.2 3.2"),
    ("cortar_depois", "M11 3.5v17|M7 7H3.5v10H7|M14.5 12h7M18.5 8.8l3.2 3.2-3.2 3.2"),
    ("ima", "M5 4.5h4v8a3 3 0 0 0 6 0v-8h4v8a7 7 0 0 1-14 0z|M5 8.5h4M15 8.5h4"),
    ("caber", "M3.5 5v14M20.5 5v14|M7 12h10M9.5 9 6.5 12l3 3M14.5 9l3 3-3 3"),
    ("camada", "M12 4l8.5 4.5L12 13 3.5 8.5z|M3.5 13l8.5 4.5L20.5 13"),
    ("ponto_cheio", "F M12 4.5l7.5 7.5-7.5 7.5L4.5 12z"),
    ("ponto_chave", "M12 4.5l7.5 7.5-7.5 7.5L4.5 12z"),
    ("som", "M4 9.5h3.5L12 5.5v13l-4.5-4H4z|M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"),
    ("mudo", "M4 9.5h3.5L12 5.5v13l-4.5-4H4z|M16 9.5l5 5M21 9.5l-5 5"),
    // --- seções
    ("conversao", "M4.5 10a7.5 7.5 0 0 1 13.4-3.7M19.5 14a7.5 7.5 0 0 1-13.4 3.7|M18.5 3v4h-4M5.5 21v-4h4"),
    ("documento", "M6 3.5h8l4.5 4.5V20a.5.5 0 0 1-.5.5H6a.5.5 0 0 1-.5-.5V4a.5.5 0 0 1 .5-.5z|M14 3.5V8h4.5|M8.5 12.5h7M8.5 16h5"),
    ("baixar", "M12 3.5v11.5M7.5 10.5 12 15l4.5-4.5M5 19.5h14"),
    ("ferramentas", "M14.5 3.8a4.8 4.8 0 0 0-5.7 6.3l-5.3 5.3a1.9 1.9 0 0 0 2.7 2.7l5.3-5.3a4.8 4.8 0 0 0 6.3-5.7l-2.9 2.9-2.4-.6-.6-2.4z"),
    // --- ferramentas
    ("redimensionar", "r 3.5 3.5 17 17 2|M14 7h3v3|M10 17H7v-3|M17 7 7 17"),
    ("comprimir", "M4 4l5 5M9 5v4H5|M20 4l-5 5M15 5v4h4|M4 20l5-5M9 19v-4H5|M20 20l-5-5M15 19v-4h4"),
    ("qualidade", "M4 7h10M18 7h2M4 17h4M12 17h8|c 16 7 2|c 10 17 2"),
    ("converter", "M4 8h15l-3.5-3.5M20 16H5l3.5 3.5"),
    ("metadados", "M3.5 12.3V4.5a1 1 0 0 1 1-1h7.8l8.2 8.2a1.5 1.5 0 0 1 0 2.1l-6.2 6.2a1.5 1.5 0 0 1-2.1 0z|c 8 8 1.4"),
    ("imagens_pdf", "M6 3.5h8l4.5 4.5V20a.5.5 0 0 1-.5.5H6a.5.5 0 0 1-.5-.5V4a.5.5 0 0 1 .5-.5z|M14 3.5V8h4.5|c 9.5 11 1.4|M5.5 18l4-3.5 2.5 2 2-1.5 4.5 3.5"),
    ("cor", "M12 3.5a8.5 8.5 0 1 0 0 17c1.2 0 1.8-.8 1.8-1.7 0-1.4-1.2-1.5-1.2-2.6 0-.9.7-1.7 1.7-1.7h2.2a4 4 0 0 0 4-4c0-4-3.8-7-8.5-7z|D 7.5 11 1.2|D 10 7 1.2|D 15 7.5 1.2"),
    ("remover_fundo", "M3.5 8V5.5a2 2 0 0 1 2-2H8M16 3.5h2.5a2 2 0 0 1 2 2V8M20.5 16v2.5a2 2 0 0 1-2 2H16M8 20.5H5.5a2 2 0 0 1-2-2V16|c 12 9.5 3|M6.5 20.5a5.5 5.5 0 0 1 11 0"),
    ("ampliar", "r 3.5 10 10.5 10.5 1.5|M13 3.5h7.5V11M20.5 3.5l-8 8"),
    ("borracha", "M8.5 20.5h12|M5 15.5l9.5-9.5a1.5 1.5 0 0 1 2.1 0l3.4 3.4a1.5 1.5 0 0 1 0 2.1L12 19.5H9z|M9.5 11l5.5 5.5"),
    ("rosto", "c 12 12 8.5|D 9 10 1.1|D 15 10 1.1|M8.5 14.5a4.5 4.5 0 0 0 7 0"),
    ("rosto_borrado", "c 12 12 8.5|M7 10h3M14 10h3|M7.5 14h9M9 17h6"),
    ("editar_ia", "M4 20l11-11|M13.5 7.5l3 3|M18 3.5v3M16.5 5h3M20 10v2M19 11h2M9 3.5v2M8 4.5h2"),
    ("texto_imagem", "M3.5 8V5.5a2 2 0 0 1 2-2H8M16 3.5h2.5a2 2 0 0 1 2 2V8M20.5 16v2.5a2 2 0 0 1-2 2H16M8 20.5H5.5a2 2 0 0 1-2-2V16|M8 8.5h8M12 8.5V16"),
    ("escanear", "M3.5 8V5.5a2 2 0 0 1 2-2H8M16 3.5h2.5a2 2 0 0 1 2 2V8M20.5 16v2.5a2 2 0 0 1-2 2H16M8 20.5H5.5a2 2 0 0 1-2-2V16|M3 12h18"),
    ("juntar", "r 3 7 7.5 10 1.5|r 13.5 7 7.5 10 1.5|M10.5 12h3"),
    ("velocidade", "M4.5 17a8.5 8.5 0 1 1 15 0|M12 13l4-5|D 12 13 1.4"),
    ("sol", "c 12 12 4|M12 2.5v2M12 19.5v2M4.6 4.6l1.4 1.4M18 18l1.4 1.4M2.5 12h2M19.5 12h2M4.6 19.4 6 18M18 6l1.4-1.4"),
    ("filme", "r 3 5 18 14 2|M7 5v14M17 5v14|M10.5 9.5l4 2.5-4 2.5z"),
    ("legenda_fixa", "r 2.5 5 19 14 2|M6 13.5h5M13 13.5h5M6 16h8"),
    ("legendas", "M4 4.5h16a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1h-9l-4.5 3.5v-3.5H4a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1z|M7 9h4M13 9h4M7 12.5h7"),
    ("traduzir", "M3.5 5.5h8M7.5 3.5v2M5 5.5c.5 3 3 5.5 6 6.5M10 5.5c-.5 3-3 5.5-6 6.5|M12.5 20.5l3.5-8.5 3.5 8.5M13.7 17.5h4.6"),
    ("silencio", "M2.5 12h2.5l2-5 3 10 2-5h1.5|M15.5 9l5 6M20.5 9l-5 6"),
    ("gravar_tela", "r 2.5 4.5 19 13 2|M8.5 21h7|D 12 11 2.6"),
    ("transcrever", "M3.5 12h1.5M7 8.5v7M10.5 6v12M14 9.5v5|M17 8.5h4M17 12h4M17 15.5h3"),
    ("separar", "M3 8c2-3 4-3 6 0s4 3 6 0 4-3 6 0|M3 16c2-3 4-3 6 0s4 3 6 0 4-3 6 0"),
    ("normalizar", "M3 5h18M3 19h18|M6 9v6M10 8v8M14 9v6M18 8v8"),
    ("tirar_ruido", "M2.5 12c1.5-4 2.5 4 4 0s2.5-4 4 0|M10.5 12h11|M17.5 7l1 2 2 1-2 1-1 2-1-2-2-1 2-1z"),
    ("melhorar_voz", "r 7 3 6 10 3|M3.5 10a6.5 6.5 0 0 0 10 5.5|M10 16.5V20|M18 13l.7 1.8 1.8.7-1.8.7-.7 1.8-.7-1.8-1.8-.7 1.8-.7z"),
    ("juntar_pdf", "M8.5 3.5h7l4 4V17a.5.5 0 0 1-.5.5h-10.5a.5.5 0 0 1-.5-.5V4a.5.5 0 0 1 .5-.5z|M4.5 7v12.5a1 1 0 0 0 1 1H15"),
    ("dividir_pdf", "M6 3.5h8l4.5 4.5V20a.5.5 0 0 1-.5.5H6a.5.5 0 0 1-.5-.5V4a.5.5 0 0 1 .5-.5z|M2.5 12.5h2M7 12.5h2M11.5 12.5h2M16 12.5h2M20.5 12.5h1"),
    ("organizar", "r 3.5 3.5 7.5 10 1|r 13 10.5 7.5 10 1|M14 6.5h3.5V8M10 17.5H6.5V16"),
    ("pdf_imagens", "M6 3.5h8l4.5 4.5V20a.5.5 0 0 1-.5.5H6a.5.5 0 0 1-.5-.5V4a.5.5 0 0 1 .5-.5z|M14 3.5V8h4.5|M8.5 12h7v5.5h-7z|M8.5 16l2-1.5 2 1 3-2"),
    ("tabela", "r 3.5 4.5 17 15 2|M3.5 9.5h17M3.5 14.5h17M9.5 9.5v10M15 9.5v10"),
    ("predefinicoes", "M6 3.5h12a1 1 0 0 1 1 1V21l-7-4-7 4V4.5a1 1 0 0 1 1-1z"),
    ("pasta_vigiada", "M3 6.5A1.5 1.5 0 0 1 4.5 5H9l2 2.5h8.5A1.5 1.5 0 0 1 21 9v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18z|M7.5 13.5s1.8-2.7 4.5-2.7 4.5 2.7 4.5 2.7-1.8 2.7-4.5 2.7-4.5-2.7-4.5-2.7z|D 12 13.5 1"),
    ("renomear", "r 3 7 13 10 1.5|M19 4v16M17 4h4M17 20h4|M6.5 12h6"),
    ("carimbo", "M9.5 11.5 8.5 7.5a3.5 3.5 0 1 1 7 0l-1 4|M4.5 15a1 1 0 0 1 1-1h13a1 1 0 0 1 1 1v2.5h-15z|M5.5 20.5h13"),
    ("qr", "r 3.5 3.5 6.5 6.5 1|r 14 3.5 6.5 6.5 1|r 3.5 14 6.5 6.5 1|R 14 14 2.5 2.5 0.5|R 18 18 2.5 2.5 0.5|R 18 14 2.5 2.5 0.5|R 14 18 2.5 2.5 0.5"),
    ("fluxos", "r 2.5 4.5 6 5 1.5|r 15.5 4.5 6 5 1.5|r 9 15 6 5 1.5|M8.5 7h7|M18.5 9.5v3a1.5 1.5 0 0 1-1.5 1.5h-2|M5.5 9.5v3A1.5 1.5 0 0 0 7 14h2"),
    ("restaurar", "r 3.5 6.5 13 13 2|M3.5 16l3.5-3 3 2.5 2-1.5 4.5 3.5|M19 2.5l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8z"),
    ("colorir", "M18.5 3.5a2 2 0 0 1 2.8 2.8l-8.8 8.8-2.8-2.8z|M9.7 12.3c-2.6 0-4.2 1.7-4.2 4.2 0 1.6-1 2.5-2 3 3 1 7.5.5 8.5-2.5"),
    ("vertical", "r 7 2.5 10 19 2|M10.5 18.5h3"),
    ("melhores", "M10.5 5.5l2.2 4.4 4.9.7-3.5 3.4.8 4.8-4.4-2.3-4.3 2.3.8-4.8-3.5-3.4 4.9-.7z|M19 2.5l.7 1.8 1.8.7-1.8.7-.7 1.8-.7-1.8-1.8-.7 1.8-.7z"),
    ("icones", "r 3.5 3.5 7 7 2|c 17 7 3.5|r 3.5 13.5 7 7 2|M17 13.5l3.5 6h-7z"),
    // --- ferramentas do editor de imagens
    ("mover", "M5.5 3.5v14.5l4-4 3 6.5 2.5-1.2-3-6.3h5.5z"),
    ("selecao", "M4 7V5.5A1.5 1.5 0 0 1 5.5 4H7M10.5 4h3M17 4h1.5A1.5 1.5 0 0 1 20 5.5V7M20 10.5v3M20 17v1.5a1.5 1.5 0 0 1-1.5 1.5H17M13.5 20h-3M7 20H5.5A1.5 1.5 0 0 1 4 18.5V17M4 13.5v-3"),
    ("retoque", "M4.9 13.1l8.2-8.2a2.8 2.8 0 0 1 4 0l2 2a2.8 2.8 0 0 1 0 4l-8.2 8.2a2.8 2.8 0 0 1-4 0l-2-2a2.8 2.8 0 0 1 0-4z|D 11 11 0.9|D 13 13 0.9|D 11 13 0.9|D 13 11 0.9"),
    ("formas", "r 3.5 3.5 10 10 1.5|c 15 15 5.5"),
    ("balde", "M5 11.5 11.5 5l7 7-6.5 6.5a1.5 1.5 0 0 1-2.1 0L5 13.6a1.5 1.5 0 0 1 0-2.1z|M5 12h13.5|M20 15.5s-1.5 2-1.5 3a1.5 1.5 0 0 0 3 0c0-1-1.5-3-1.5-3z"),
    ("degrade", "r 3.5 4.5 17 15 2|F M12 4.5h6.5a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H12z|M8 4.5v15"),
    ("conta_gotas", "M13 6l5 5-8.5 8.5H5.5v-4z|M15.5 3.5a2.1 2.1 0 0 1 3 0l2 2a2.1 2.1 0 0 1 0 3L18 11l-5-5z"),
    ("adicionar_imagem", "r 3.5 5.5 14 13 2|M3.5 15l3.5-3 3 2.5 2-1.5 5.5 4.5|M19.5 3v6M16.5 6h6"),
    ("gravador", "r 9 3 6 11 3|M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21|D 19.5 4.5 1.6"),
    ("otimizar", "M4.2 18A9 9 0 1 1 19.8 18|M12 14.5l4.5-5|D 12 14.5 1.6|M12 6V7.5M6 12.5h1.5M16.5 12.5H18"),
];

/// O ícone de cada glifo da fonte do Windows que o app usava (para os lugares que ainda guardam o glifo).
pub fn glyph_name(c: char) -> &'static str {
    match c as u32 {
        0xE706 => "sol",
        0xE70D => "chevron_baixo",
        0xE70E => "chevron_cima",
        0xE70F => "editar_ia",
        0xE710 => "mais",
        0xE711 => "fechar",
        0xE712 => "mais_acoes",
        0xE713 => "ajustes",
        0xE714 => "video",
        0xE71D => "apps",
        0xE71F => "zoom_menos",
        0xE720 => "microfone",
        0xE721 => "buscar",
        0xE722 => "camera",
        0xE72E => "cadeado",
        0xE734 => "estrela",
        0xE735 => "estrela_cheia",
        0xE73E => "ok",
        0xE740 => "redimensionar",
        0xE74A => "seta_cima",
        0xE74B => "seta_baixo",
        0xE74D => "apagar",
        0xE74F => "mudo",
        0xE75C => "borracha",
        0xE767 => "som",
        0xE768 => "tocar",
        0xE769 => "pausar",
        0xE76B => "chevron_esquerda",
        0xE76C => "chevron_direita",
        0xE771 => "editor",
        0xE77B => "rosto",
        0xE77F => "colar",
        0xE783 => "erro",
        0xE785 => "cadeado_aberto",
        0xE790 => "cor",
        0xE7A6 => "refazer",
        0xE7A7 => "desfazer",
        0xE7A8 => "recortar",
        0xE7AD => "girar",
        0xE7B3 => "olho",
        0xE7C1 => "marcador",
        0xE7C8 => "gravar",
        0xE7EF => "tirar_ruido",
        0xE7F0 => "legendas",
        0xE7F4 => "gravar_tela",
        0xE80F => "inicio",
        0xE81C => "historico",
        0xE81E => "predefinicoes",
        0xE838 => "pasta_abrir",
        0xE892 => "pular_inicio",
        0xE894 => "limpar",
        0xE895 => "conversao",
        0xE896 => "baixar",
        0xE898 => "enviar",
        0xE8A0 => "comprimir",
        0xE8A1 => "tabela",
        0xE8A3 => "zoom_mais",
        0xE8A5 => "documento",
        0xE8AB => "converter",
        0xE8AC => "renomear",
        0xE8B2 => "filme",
        0xE8B3 => "remover_fundo",
        0xE8B7 => "pasta",
        0xE8B9 => "imagem",
        0xE8BC => "legenda_fixa",
        0xE8BD => "falas",
        0xE8C1 => "traduzir",
        0xE8C6 => "dividir",
        0xE8C8 => "copiar",
        0xE8D2 => "texto",
        0xE8D6 => "audio",
        0xE8D7 => "cadeado_aberto",
        0xE8E4 => "transcrever",
        0xE8E9 => "texto_imagem",
        0xE8EC => "carimbo",
        0xE8F1 => "organizar",
        0xE8F4 => "agrupar",
        0xE8FD => "fila",
        0xE8FE => "escanear",
        0xE90F => "ferramentas",
        0xE916 => "velocidade",
        0xE91B => "pdf_imagens",
        0xE945 => "ia",
        0xE946 => "info",
        0xE95E => "restaurar",
        0xE9A6 => "qualidade",
        0xE9D9 => "normalizar",
        0xE9E9 => "separar",
        0xE9F5 => "fluxos",
        0xEA86 => "juntar",
        0xEA90 => "imagens_pdf",
        0xEB9F => "imagem",
        0xEC4F => "audio",
        0xED14 => "qr",
        _ => "apps",
    }
}

/// Um ícone pelo nome ou pelo glifo antigo.
pub trait IconId {
    fn name(&self) -> &'static str;
}

impl IconId for char {
    fn name(&self) -> &'static str {
        glyph_name(*self)
    }
}

impl IconId for &'static str {
    fn name(&self) -> &'static str {
        self
    }
}

// ------------------------------------------------------------------ desenho

fn spec(name: &str) -> &'static str {
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s).unwrap_or("r 4 4 16 16 2")
}

fn gear() -> String {
    let (n, ro, ri) = (8, 9.0f32, 7.1f32);
    let mut d = String::new();
    for i in 0..n * 4 {
        let a = (i as f32 / (n * 4) as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let r = if i % 4 < 2 { ro } else { ri };
        d.push_str(&format!("{}{:.2} {:.2}", if i == 0 { 'M' } else { 'L' }, 12.0 + r * a.cos(), 12.0 + r * a.sin()));
    }
    d.push('Z');
    d
}

fn nums(s: &str) -> Vec<f32> {
    s.split_whitespace().filter_map(|v| v.parse().ok()).collect()
}

/// Lê um caminho SVG (M L H V C S Q A Z, maiúsculas e minúsculas).
fn parse_path(d: &str) -> Option<tiny_skia::Path> {
    // separa comandos e números ("M3.5 10.5l8.5 7", "a.5.5 0 0 1-.5.5", "1-.5")
    let mut toks: Vec<String> = Vec::new();
    let b = d.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_alphabetic() {
            toks.push(c.to_string());
            i += 1;
        } else if c == '-' || c == '.' || c.is_ascii_digit() {
            let start = i;
            let mut seen_dot = c == '.';
            i += 1;
            while i < b.len() {
                let ch = b[i] as char;
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            toks.push(d[start..i].to_string());
        } else {
            i += 1;
        }
    }
    let mut pb = PathBuilder::new();
    let (mut x, mut y, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let (mut lcx, mut lcy) = (0.0f32, 0.0f32);
    let mut last = 'M';
    let mut k = 0;
    let mut cmd = 'M';
    let num = |k: &mut usize| -> Option<f32> {
        let v = toks.get(*k)?.parse().ok()?;
        *k += 1;
        Some(v)
    };
    while k < toks.len() {
        if toks[k].chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            cmd = toks[k].chars().next().unwrap();
            k += 1;
            if cmd == 'Z' || cmd == 'z' {
                pb.close();
                x = sx;
                y = sy;
                last = 'Z';
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            'M' => {
                let (a, b2) = (num(&mut k)? + ox, num(&mut k)? + oy);
                pb.move_to(a, b2);
                (x, y, sx, sy) = (a, b2, a, b2);
                // números depois do M são linhas
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                let (a, b2) = (num(&mut k)? + ox, num(&mut k)? + oy);
                pb.line_to(a, b2);
                (x, y) = (a, b2);
            }
            'H' => {
                x = num(&mut k)? + ox;
                pb.line_to(x, y);
            }
            'V' => {
                y = num(&mut k)? + oy;
                pb.line_to(x, y);
            }
            'C' => {
                let v = [num(&mut k)?, num(&mut k)?, num(&mut k)?, num(&mut k)?, num(&mut k)?, num(&mut k)?];
                let (x1, y1, x2, y2, ex, ey) = (v[0] + ox, v[1] + oy, v[2] + ox, v[3] + oy, v[4] + ox, v[5] + oy);
                pb.cubic_to(x1, y1, x2, y2, ex, ey);
                (lcx, lcy, x, y) = (x2, y2, ex, ey);
            }
            'S' => {
                let v = [num(&mut k)?, num(&mut k)?, num(&mut k)?, num(&mut k)?];
                let (x1, y1) = if matches!(last, 'C' | 'S') { (2.0 * x - lcx, 2.0 * y - lcy) } else { (x, y) };
                let (x2, y2, ex, ey) = (v[0] + ox, v[1] + oy, v[2] + ox, v[3] + oy);
                pb.cubic_to(x1, y1, x2, y2, ex, ey);
                (lcx, lcy, x, y) = (x2, y2, ex, ey);
            }
            'Q' => {
                let v = [num(&mut k)?, num(&mut k)?, num(&mut k)?, num(&mut k)?];
                let (x1, y1, ex, ey) = (v[0] + ox, v[1] + oy, v[2] + ox, v[3] + oy);
                pb.quad_to(x1, y1, ex, ey);
                (x, y) = (ex, ey);
            }
            'A' => {
                let v = [num(&mut k)?, num(&mut k)?, num(&mut k)?, num(&mut k)?, num(&mut k)?, num(&mut k)?, num(&mut k)?];
                let (ex, ey) = (v[5] + ox, v[6] + oy);
                arc(&mut pb, x, y, v[0], v[1], v[2], v[3] != 0.0, v[4] != 0.0, ex, ey);
                (x, y) = (ex, ey);
            }
            _ => return None,
        }
        last = cmd.to_ascii_uppercase();
    }
    pb.finish()
}

/// Arco elíptico do SVG em curvas cúbicas.
#[allow(clippy::too_many_arguments)]
fn arc(pb: &mut PathBuilder, x1: f32, y1: f32, rx: f32, ry: f32, rot: f32, large: bool, sweep: bool, x2: f32, y2: f32) {
    if (x1 - x2).abs() < 1e-6 && (y1 - y2).abs() < 1e-6 {
        return;
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-6 || ry < 1e-6 {
        pb.line_to(x2, y2);
        return;
    }
    let phi = rot.to_radians();
    let (cp, sp) = (phi.cos(), phi.sin());
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (x1p, y1p) = (cp * dx + sp * dy, -sp * dx + cp * dy);
    let lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lam > 1.0 {
        rx *= lam.sqrt();
        ry *= lam.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut co = (num / den).max(0.0).sqrt();
    if large == sweep {
        co = -co;
    }
    let (cxp, cyp) = (co * rx * y1p / ry, -co * ry * x1p / rx);
    let (cx, cy) = (cp * cxp - sp * cyp + (x1 + x2) / 2.0, sp * cxp + cp * cyp + (y1 + y2) / 2.0);
    let ang = |ux: f32, uy: f32, vx: f32, vy: f32| {
        let a = (ux * vx + uy * vy) / ((ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt());
        let s = if ux * vy - uy * vx < 0.0 { -1.0 } else { 1.0 };
        s * a.clamp(-1.0, 1.0).acos()
    };
    let t1 = ang(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut dt = ang((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
    if !sweep && dt > 0.0 {
        dt -= std::f32::consts::TAU;
    } else if sweep && dt < 0.0 {
        dt += std::f32::consts::TAU;
    }
    let segs = (dt.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = dt / segs as f32;
    let kk = 4.0 / 3.0 * (step / 4.0).tan();
    let pt = |t: f32| {
        let (c, s) = (t.cos(), t.sin());
        (cx + rx * c * cp - ry * s * sp, cy + rx * c * sp + ry * s * cp)
    };
    let der = |t: f32| {
        let (c, s) = (t.cos(), t.sin());
        (-rx * s * cp - ry * c * sp, -rx * s * sp + ry * c * cp)
    };
    let mut t = t1;
    for _ in 0..segs {
        let (p0, p3) = (pt(t), pt(t + step));
        let (d0, d3) = (der(t), der(t + step));
        pb.cubic_to(p0.0 + kk * d0.0, p0.1 + kk * d0.1, p3.0 - kk * d3.0, p3.1 - kk * d3.1, p3.0, p3.1);
        t += step;
    }
}

fn rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    if r <= 0.01 {
        return tiny_skia::Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect);
    }
    let d = format!(
        "M{} {}H{}A{r} {r} 0 0 1 {} {}V{}A{r} {r} 0 0 1 {} {}H{}A{r} {r} 0 0 1 {} {}V{}A{r} {r} 0 0 1 {} {}Z",
        x + r,
        y,
        x + w - r,
        x + w,
        y + r,
        y + h - r,
        x + w - r,
        y + h,
        x + r,
        x,
        y + h - r,
        y + r,
        x + r,
        y
    );
    parse_path(&d)
}

fn circle_path(cx: f32, cy: f32, r: f32) -> Option<tiny_skia::Path> {
    PathBuilder::from_circle(cx, cy, r)
}

/// Desenha o ícone em `px`×`px`, branco sobre transparente (pré-multiplicado).
pub fn raster(name: &str, px: u32) -> Option<Pixmap> {
    let px = px.clamp(8, 512);
    let mut pm = Pixmap::new(px, px)?;
    let s = px as f32 / 24.0;
    let ts = Transform::from_scale(s, s);
    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, 255);
    paint.anti_alias = true;
    // traço de 1,5 na grade de 24, nunca mais fino que 1 pixel
    let stroke = Stroke { width: (1.5f32).max(1.0 / s), line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    let gear = gear();
    for el in spec(name).split('|') {
        let el = el.trim();
        let (head, rest) = el.split_at(el.find(' ').unwrap_or(el.len()));
        let rest = rest.trim();
        match head {
            "G" => {
                if let Some(p) = parse_path(&gear) {
                    pm.stroke_path(&p, &paint, &stroke, ts, None);
                }
            }
            "c" => {
                let v = nums(rest);
                if let Some(p) = circle_path(v[0], v[1], v[2]) {
                    pm.stroke_path(&p, &paint, &stroke, ts, None);
                }
            }
            "D" => {
                let v = nums(rest);
                if let Some(p) = circle_path(v[0], v[1], v[2]) {
                    pm.fill_path(&p, &paint, FillRule::Winding, ts, None);
                }
            }
            "r" | "R" => {
                let v = nums(rest);
                if let Some(p) = rect_path(v[0], v[1], v[2], v[3], v.get(4).copied().unwrap_or(0.0)) {
                    if head == "r" {
                        pm.stroke_path(&p, &paint, &stroke, ts, None);
                    } else {
                        pm.fill_path(&p, &paint, FillRule::Winding, ts, None);
                    }
                }
            }
            "F" => {
                if let Some(p) = parse_path(rest) {
                    pm.fill_path(&p, &paint, FillRule::Winding, ts, None);
                }
            }
            _ => {
                if let Some(p) = parse_path(el) {
                    pm.stroke_path(&p, &paint, &stroke, ts, None);
                }
            }
        }
    }
    Some(pm)
}

fn cache() -> &'static Mutex<HashMap<(&'static str, u32), egui::TextureHandle>> {
    static C: OnceLock<Mutex<HashMap<(&'static str, u32), egui::TextureHandle>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// A textura do ícone para `size` pontos na tela.
pub fn texture(ctx: &egui::Context, id: impl IconId, size: f32) -> Option<egui::TextureHandle> {
    let name = id.name();
    let px = (size * ctx.pixels_per_point()).round().max(8.0) as u32;
    let key = (name, px);
    if let Some(t) = cache().lock().unwrap().get(&key) {
        return Some(t.clone());
    }
    let pm = raster(name, px)?;
    let ci = egui::ColorImage::from_rgba_premultiplied([px as usize, px as usize], pm.data());
    let tex = ctx.load_texture(format!("icone_{name}_{px}"), ci, egui::TextureOptions::LINEAR);
    cache().lock().unwrap().insert(key, tex.clone());
    Some(tex)
}

/// Pinta o ícone no quadrado `rect`, na cor `color`.
pub fn paint(painter: &egui::Painter, id: impl IconId, rect: Rect, color: Color32) {
    let size = rect.width().min(rect.height());
    let ctx = painter.ctx();
    let Some(tex) = texture(ctx, id, size) else { return };
    // alinhado aos pixels da tela: nítido
    let ppp = ctx.pixels_per_point();
    let min = Pos2::new(((rect.center().x - size / 2.0) * ppp).round() / ppp, ((rect.center().y - size / 2.0) * ppp).round() / ppp);
    painter.image(tex.id(), Rect::from_min_size(min, vec2(size, size)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), color);
}

/// Como `painter.text`, mas com um ícone de `size` pontos.
pub fn text(painter: &egui::Painter, pos: Pos2, align: Align2, id: impl IconId, size: f32, color: Color32) -> Rect {
    let r = align.anchor_size(pos, vec2(size, size));
    paint(painter, id, r, color);
    r
}

/// O contexto e a cor do texto do tema (o app atualiza a cada quadro), para `img` não precisar da `Ui`.
static CTX: OnceLock<egui::Context> = OnceLock::new();
static TEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xFFFF_FFFF);

pub fn set_frame(ctx: &egui::Context, text: Color32) {
    let _ = CTX.set(ctx.clone());
    TEXT.store(u32::from_le_bytes(text.to_array()), std::sync::atomic::Ordering::Relaxed);
}

fn text_color() -> Color32 {
    let [r, g, b, a] = TEXT.load(std::sync::atomic::Ordering::Relaxed).to_le_bytes();
    Color32::from_rgba_premultiplied(r, g, b, a)
}

/// O ícone como imagem na cor do texto do tema (para `Button::image`, `ui.add`, `menu_image_button`).
pub fn img(id: impl IconId, size: f32) -> egui::Image<'static> {
    img_c(id, size, text_color())
}

pub fn img_c(id: impl IconId, size: f32, color: Color32) -> egui::Image<'static> {
    match CTX.get() {
        Some(ctx) => image_c(ctx, id, size, color),
        None => egui::Image::from_texture(egui::load::SizedTexture::new(egui::TextureId::default(), vec2(size, size))),
    }
}

/// O ícone como imagem (para `Button::image`, `ui.add`), na cor do texto.
pub fn image(ui: &Ui, id: impl IconId, size: f32) -> egui::Image<'static> {
    image_c(ui.ctx(), id, size, ui.visuals().text_color())
}

pub fn image_c(ctx: &egui::Context, id: impl IconId, size: f32, color: Color32) -> egui::Image<'static> {
    match texture(ctx, id, size) {
        Some(t) => egui::Image::from_texture(egui::load::SizedTexture::new(t.id(), vec2(size, size))).tint(color),
        None => egui::Image::from_texture(egui::load::SizedTexture::new(egui::TextureId::default(), vec2(size, size))),
    }
}

/// Botão só de ícone, sem moldura (realce ao passar o mouse), com a dica.
pub fn button(ui: &mut Ui, id: impl IconId, tip: &str, enabled: bool) -> bool {
    let img = image(ui, id, 16.0);
    ui.add_enabled(enabled, egui::Button::image(img).frame(false).min_size(vec2(28.0, 28.0))).on_hover_text(crate::i18n::tr(tip)).clicked()
}

/// Botão de ícone que liga e desliga (fica na cor de destaque quando ligado).
#[allow(dead_code)]
pub fn toggle(ui: &mut Ui, id: impl IconId, tip: &str, on: bool, accent: Color32) -> bool {
    let color = if on { accent } else { ui.visuals().text_color() };
    let img = image_c(ui.ctx(), id, 16.0, color);
    let fill = if on { ui.visuals().selection.bg_fill } else { Color32::TRANSPARENT };
    ui.add(egui::Button::image(img).fill(fill).stroke(egui::Stroke::NONE).min_size(vec2(28.0, 28.0))).on_hover_text(crate::i18n::tr(tip)).clicked()
}

/// Botão com ícone e texto.
pub fn labeled(ui: &mut Ui, id: impl IconId, text: &str, selected: bool) -> egui::Response {
    let img = image(ui, id, 15.0);
    let b = egui::Button::image_and_text(img, crate::i18n::tr(text)).min_size(vec2(0.0, 28.0));
    ui.add(if selected { b.fill(ui.visuals().selection.bg_fill).stroke(ui.visuals().widgets.inactive.bg_stroke) } else { b })
}
