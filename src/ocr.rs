//! Texto de imagem (OCR), sem internet: no Windows, o reconhecedor que já vem nele (Windows.Media.Ocr); no Linux, o
//! Tesseract (`tesseract`, pacote `tesseract-ocr` e os idiomas `tesseract-ocr-por`, `-eng`…).

use std::path::Path;

use crate::{imaging, tools};

/// Uma palavra reconhecida e sua caixa (em pixels da imagem: x, y, largura, altura).
pub struct Word {
    pub text: String,
    pub rect: (f32, f32, f32, f32),
}

/// Prepara a imagem para o OCR: dentro do limite de tamanho e ampliada se for pequena (prints de texto miúdo).
fn prepare(path: &Path) -> Result<image::DynamicImage, String> {
    let img = imaging::load(path)?;
    let max = max_dimension();
    let img = if img.width() > max || img.height() > max { img.resize(max, max, image::imageops::FilterType::Lanczos3) } else { img };
    Ok(if img.width().max(img.height()) < 800 {
        let s = (1200 / img.width().max(img.height()).max(1)).clamp(1, 4);
        img.resize(img.width() * s, img.height() * s, image::imageops::FilterType::CatmullRom)
    } else {
        img
    })
}

/// Lê o texto da imagem. `lang` vazio = idiomas do perfil do usuário.
pub fn recognize(path: &Path, lang: &str) -> Result<String, String> {
    let engine = engine(lang)?;
    // o OCR do Windows tem limite de tamanho e lê poucos formatos: entrega sempre um PNG do tamanho certo
    let img = prepare(path)?;
    let tmp = std::env::temp_dir().join(format!("conver_ocr_{}_{}.png", tools::temp_tag(), tools::file_size(path)));
    img.save(&tmp).map_err(|e| e.to_string())?;
    let result = text_of(&engine, &tmp);
    let _ = std::fs::remove_file(&tmp);
    result
}

#[cfg(windows)]
pub use win::*;
#[cfg(not(windows))]
pub use tess::*;

#[cfg(windows)]
mod win {
    use std::path::Path;

    use windows::Globalization::Language;
    use windows::Graphics::Imaging::BitmapDecoder;
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::{FileAccessMode, StorageFile};
    use windows::Storage::Streams::InMemoryRandomAccessStream;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::HSTRING;

    use super::Word;

    pub type Engine = OcrEngine;

    pub(crate) fn init() {
        // SAFETY: inicializa o WinRT nesta thread; chamar de novo só devolve um aviso.
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
    }

    fn err(e: windows::core::Error) -> String {
        e.message().to_string()
    }

    /// Idiomas de OCR instalados no Windows: (código, nome).
    pub fn languages() -> Vec<(String, String)> {
        init();
        let Ok(list) = OcrEngine::AvailableRecognizerLanguages() else { return Vec::new() };
        list.into_iter()
            .filter_map(|l| Some((l.LanguageTag().ok()?.to_string(), l.DisplayName().ok()?.to_string())))
            .collect()
    }

    /// Reconhecedor para o idioma (`lang` vazio = idiomas do perfil do usuário).
    pub fn engine(lang: &str) -> Result<Engine, String> {
        init();
        if lang.is_empty() {
            OcrEngine::TryCreateFromUserProfileLanguages().map_err(err)
        } else {
            let l = Language::CreateLanguage(&HSTRING::from(lang)).map_err(err)?;
            OcrEngine::TryCreateFromLanguage(&l).map_err(|_| format!("o idioma {lang} não está instalado para OCR no Windows."))
        }
    }

    pub fn max_dimension() -> u32 {
        init();
        OcrEngine::MaxImageDimension().unwrap_or(2600)
    }

    fn lines_of(engine: &Engine, bitmap: &windows::Graphics::Imaging::SoftwareBitmap) -> windows::core::Result<Vec<Vec<Word>>> {
        let result = engine.RecognizeAsync(bitmap)?.join()?;
        let mut lines = Vec::new();
        for line in result.Lines()? {
            let mut ws = Vec::new();
            for w in line.Words()? {
                let r = w.BoundingRect()?;
                ws.push(Word { text: w.Text()?.to_string(), rect: (r.X, r.Y, r.Width, r.Height) });
            }
            lines.push(ws);
        }
        Ok(lines)
    }

    /// Palavras de uma imagem PNG (bytes), por linha, e o tamanho dela em pixels.
    pub fn words_png(engine: &Engine, png: &[u8]) -> Result<(Vec<Vec<Word>>, (u32, u32)), String> {
        (|| -> windows::core::Result<_> {
            let stream = InMemoryRandomAccessStream::new()?;
            let writer = windows::Storage::Streams::DataWriter::CreateDataWriter(&stream)?;
            writer.WriteBytes(png)?;
            writer.StoreAsync()?.join()?;
            writer.FlushAsync()?.join()?;
            writer.DetachStream()?;
            stream.Seek(0)?;
            let decoder = BitmapDecoder::CreateAsync(&stream)?.join()?;
            let bmp = decoder.GetSoftwareBitmapAsync()?.join()?;
            Ok((lines_of(engine, &bmp)?, (decoder.PixelWidth()?, decoder.PixelHeight()?)))
        })()
        .map_err(err)
    }

    pub(super) fn text_of(engine: &Engine, png: &Path) -> Result<String, String> {
        (|| -> windows::core::Result<String> {
            let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(png.as_os_str()))?.join()?;
            let stream = file.OpenAsync(FileAccessMode::Read)?.join()?;
            let decoder = BitmapDecoder::CreateAsync(&stream)?.join()?;
            let bitmap = decoder.GetSoftwareBitmapAsync()?.join()?;
            let result = engine.RecognizeAsync(&bitmap)?.join()?;
            let mut lines = Vec::new();
            for line in result.Lines()? {
                lines.push(line.Text()?.to_string());
            }
            Ok(lines.join("\n"))
        })()
        .map_err(err)
    }
}

#[cfg(not(windows))]
mod tess {
    use std::path::Path;

    use super::Word;
    use crate::tools;

    /// Os idiomas (códigos do Tesseract, como "por+eng") que o reconhecedor vai usar.
    pub struct Engine {
        langs: String,
    }

    #[allow(dead_code)]
    pub(crate) fn init() {}

    // i18n: fora
    /// Códigos do Tesseract e da língua (ISO 639-1) dos idiomas mais comuns.
    const CODES: &[(&str, &str)] = &[
        ("por", "pt"), ("eng", "en"), ("spa", "es"), ("fra", "fr"), ("deu", "de"), ("ita", "it"), ("pol", "pl"), ("rus", "ru"),
        ("ukr", "uk"), ("tur", "tr"), ("ara", "ar"), ("fas", "fa"), ("urd", "ur"), ("ind", "id"), ("vie", "vi"), ("swa", "sw"),
        ("hau", "ha"), ("jpn", "ja"), ("kor", "ko"), ("chi_sim", "zh"), ("chi_tra", "zh-TW"), ("nld", "nl"), ("hin", "hi"),
    ];
    // i18n: dentro

    fn tesseract() -> Result<std::path::PathBuf, String> {
        tools::find_tool("tesseract").ok_or_else(|| "o Tesseract não está instalado (no Ubuntu: sudo apt install tesseract-ocr tesseract-ocr-por).".to_string())
    }

    /// O Tesseract pronto para rodar (no Android, com a pasta dos idiomas baixados).
    fn command() -> Result<std::process::Command, String> {
        #[allow(unused_mut)]
        let mut c = tools::command(&tesseract()?);
        #[cfg(target_os = "android")]
        c.env("TESSDATA_PREFIX", android::dir());
        Ok(c)
    }

    /// Android: o Tesseract vai no APK, e cada idioma (tessdata_fast 4.1.0) é baixado na primeira vez que é usado.
    #[cfg(target_os = "android")]
    mod android {
        use std::path::PathBuf;

        // i18n: fora
        /// Código, SHA-256 e tamanho de cada idioma.
        const DATA: &[(&str, &str, u64)] = &[
            ("por", "c4932b937207a9514b7514d518b931a99938c02a28a5a5a553f8599ed58b7deb", 1_982_756),
            ("eng", "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2", 4_113_088),
            ("spa", "6f2e04d02774a18f01bed44b1111f2cd7f3ba7ac9dc4373cd3f898a40ea6b464", 2_294_433),
            ("fra", "ced037562e8c80c13122dece28dd477d399af80911a28791a66a63ac1e3445ca", 1_130_365),
            ("deu", "19d219bbb6672c869d20a9636c6816a81eb9a71796cb93ebe0cb1530e2cdb22d", 1_525_436),
            ("ita", "b8f89e1e785118dac4d51ae042c029a64edb5c3ee42ef73027a6d412748d8827", 2_701_314),
            ("pol", "c4476cdbc0e33d898d32345122b7be1cbf85ace15f920f06c7714756e1ef79b2", 4_765_518),
            ("rus", "e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225", 3_861_738),
            ("ukr", "d59e53e2bded32f4445f124b4b00240fcac7e8044c003ab822ccb94f0b3db59b", 3_825_102),
            ("tur", "7393381111e1152420fc4092cb44eef4237580d21b92bf30d7d221aad192c6b7", 4_550_554),
            ("ara", "e3206d3dc87fd50c24a0fb9f01838615911d25168f4e64415244b67d2bb3e729", 1_432_056),
            ("fas", "db1c0a91208aff00d3cf1ed2c1d23f76419afd5f024688b4f71adc3f2ce4a505", 431_500),
            ("urd", "62e8250ce2a994106e313a82e26a516a39e2cf159d0ce3c5b5008387fd0d555f", 1_398_718),
            ("ind", "69786901da87ab8766c1ea7fbb10b28f2110c14da3f6c8f2735df131fba95d88", 1_122_661),
            ("vie", "79df64caf7bcfb2a27df5042ecb6121e196eada34da774956995747636d5bfa1", 531_275),
            ("swa", "395439d1ec308535066cbaea9b15e0e4cc81f8609170af76ab7e7e8d3ec42f3e", 2_167_651),
            ("jpn", "1f5de9236d2e85f5fdf4b3c500f2d4926f8d9449f28f5394472d9e8d83b91b4d", 2_471_260),
            ("kor", "6b85e11d9bbf07863b97b3523b1b112844c43e713df8b66418a081fd1060b3b2", 1_677_415),
            ("chi_sim", "a5fcb6f0db1e1d6d8522f39db4e848f05984669172e584e8d76b6b3141e1f730", 2_469_156),
            ("chi_tra", "529c5b5797d64b126065cd55f2bb4c7fd7b15790798091b1ff259941a829330b", 2_366_642),
            ("nld", "ced0e5e046a84c908a6aa7accbef9a232c4a5d9a8276691b81c6ee64d02963f6", 6_050_296),
            ("hin", "4c73ffc59d497c186b19d1e90f5d721d678ea6b2e277b719bee4e2af12271825", 1_122_751),
        ];
        // i18n: dentro

        pub fn dir() -> PathBuf {
            crate::tools::app_dir().join("modelos").join("tessdata")
        }

        /// Todos os idiomas que podem ser usados (baixados ou não).
        pub fn available() -> Vec<String> {
            DATA.iter().map(|(c, _, _)| c.to_string()).collect()
        }

        /// Baixa o idioma se faltar.
        pub fn ensure(code: &str) -> Result<(), String> {
            let (_, sha, size) = DATA.iter().find(|(c, _, _)| *c == code).ok_or_else(|| format!("o idioma {code} não está disponível para o OCR."))?;
            let file = dir().join(format!("{code}.traineddata"));
            if file.is_file() {
                return Ok(());
            }
            std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
            let url = format!("https://github.com/tesseract-ocr/tessdata_fast/raw/4.1.0/{code}.traineddata");
            // i18n: fora
            let label = format!("OCR {code}");
            // i18n: dentro
            crate::ai::download_verified(&url, &file, sha, *size, &label, &|_| {}, &|| false)
        }
    }

    fn installed() -> Vec<String> {
        #[cfg(target_os = "android")]
        return android::available();
        #[allow(unreachable_code)]
        let Ok(out) = command().and_then(|mut c| c.arg("--list-langs").output().map_err(|e| e.to_string())) else { return Vec::new() };
        // a lista sai no stdout (versões novas) ou no stderr (antigas); a 1ª linha é o cabeçalho
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        text.lines().skip_while(|l| !l.contains("List of")).skip(1).map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && l != "osd").collect()
    }

    /// Idiomas instalados para o Tesseract: (código, nome).
    pub fn languages() -> Vec<(String, String)> {
        installed()
            .into_iter()
            .map(|c| {
                let iso = CODES.iter().find(|(t, _)| *t == c).map(|(_, i)| *i).unwrap_or("");
                let name = if iso.is_empty() { c.clone() } else { crate::subdl::native_name(iso, &c) };
                (c, name)
            })
            .collect()
    }

    /// Reconhecedor para o idioma (`lang` vazio = o idioma do sistema e inglês, os que estiverem instalados).
    pub fn engine(lang: &str) -> Result<Engine, String> {
        tesseract()?;
        let have = installed();
        if !lang.is_empty() {
            if !have.iter().any(|h| h == lang) {
                return Err(format!("o idioma {lang} não está instalado para o Tesseract."));
            }
            #[cfg(target_os = "android")]
            android::ensure(lang)?;
            return Ok(Engine { langs: lang.to_string() });
        }
        // Android: não há $LANG; vale o idioma do Conver
        #[cfg(target_os = "android")]
        let sys = crate::i18n::current().code.to_string();
        #[cfg(not(target_os = "android"))]
        let sys = std::env::var("LANG").unwrap_or_default();
        let iso = sys.split(['_', '.', '-']).next().unwrap_or("");
        let mut want: Vec<&str> = CODES.iter().filter(|(_, i)| *i == iso).map(|(t, _)| *t).collect();
        want.push("eng");
        let langs: Vec<&str> = want.into_iter().filter(|w| have.iter().any(|h| h == w)).collect();
        if langs.is_empty() {
            return Err("nenhum idioma instalado para o Tesseract (no Ubuntu: sudo apt install tesseract-ocr-por).".into());
        }
        #[cfg(target_os = "android")]
        for l in &langs {
            android::ensure(l)?;
        }
        Ok(Engine { langs: langs.join("+") })
    }

    pub fn max_dimension() -> u32 {
        4000
    }

    fn run(engine: &Engine, png: &Path, kind: &str) -> Result<String, String> {
        let out = command()?.arg(png).arg("stdout").args(["-l", &engine.langs]).args(if kind.is_empty() { vec![] } else { vec![kind] }).output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("falha no OCR: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Palavras de uma imagem PNG (bytes), por linha, e o tamanho dela em pixels.
    pub fn words_png(engine: &Engine, png: &[u8]) -> Result<(Vec<Vec<Word>>, (u32, u32)), String> {
        let img = image::load_from_memory(png).map_err(|e| e.to_string())?;
        let tmp = std::env::temp_dir().join(format!("conver_ocr_{}.png", tools::temp_tag()));
        std::fs::write(&tmp, png).map_err(|e| e.to_string())?;
        let tsv = run(engine, &tmp, "tsv");
        let _ = std::fs::remove_file(&tmp);
        // nível 5 = palavra: page block par line word left top width height conf text
        let mut lines: Vec<((u32, u32, u32), Vec<Word>)> = Vec::new();
        for row in tsv?.lines().skip(1) {
            let c: Vec<&str> = row.split('\t').collect();
            if c.len() < 12 || c[0] != "5" || c[11].trim().is_empty() {
                continue;
            }
            let n = |i: usize| c[i].parse::<f32>().unwrap_or(0.0);
            let key = (n(2) as u32, n(3) as u32, n(4) as u32);
            let w = Word { text: c[11].to_string(), rect: (n(6), n(7), n(8), n(9)) };
            match lines.last_mut() {
                Some((k, ws)) if *k == key => ws.push(w),
                _ => lines.push((key, vec![w])),
            }
        }
        Ok((lines.into_iter().map(|(_, ws)| ws).collect(), (img.width(), img.height())))
    }

    pub(super) fn text_of(engine: &Engine, png: &Path) -> Result<String, String> {
        Ok(run(engine, png, "")?.trim_end().to_string())
    }
}
