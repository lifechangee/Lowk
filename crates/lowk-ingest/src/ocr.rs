use lowk_types::{AppError, ErrorCode, Result};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct OcrOutput {
    pub text: String,
    pub confidence: Option<f32>,
}

pub trait Ocr: Send + Sync {
    fn available(&self) -> bool;
    fn name(&self) -> &'static str;
    fn recognize_image(&self, path: &Path, languages: &[String]) -> Result<OcrOutput>;
    fn recognize_pdf_page(&self, pdf: &Path, page_index: usize, languages: &[String]) -> Result<OcrOutput>;
}

pub struct NoOcr;
impl Ocr for NoOcr {
    fn available(&self) -> bool {
        false
    }
    fn name(&self) -> &'static str {
        "none"
    }
    fn recognize_image(&self, _: &Path, _: &[String]) -> Result<OcrOutput> {
        Err(unavailable())
    }
    fn recognize_pdf_page(&self, _: &Path, _: usize, _: &[String]) -> Result<OcrOutput> {
        Err(unavailable())
    }
}

pub(crate) fn unavailable() -> AppError {
    AppError::new(ErrorCode::OcrFailed)
        .with_param("reason", "unavailable")
        .with_detail("no OCR engine on this platform")
}

pub fn platform_ocr() -> Box<dyn Ocr> {
    #[cfg(target_os = "macos")]
    {
        Box::new(crate::ocr_macos::Vision)
    }
    #[cfg(windows)]
    {
        Box::new(crate::ocr_windows::WinOcr)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Box::new(NoOcr)
    }
}

pub(crate) fn bcp47(tag: &str) -> String {
    let t = tag.replace('_', "-");
    if t.contains('-') {
        return t;
    }
    match t.to_ascii_lowercase().as_str() {
        "ru" => "ru-RU",
        "en" => "en-US",
        "uk" => "uk-UA",
        "de" => "de-DE",
        "fr" => "fr-FR",
        "es" => "es-ES",
        "it" => "it-IT",
        "pt" => "pt-BR",
        other => return other.to_string(),
    }
    .to_string()
}

pub(crate) fn languages_or_default(langs: &[String]) -> Vec<String> {
    if langs.is_empty() {
        vec!["ru-RU".into(), "en-US".into()]
    } else {
        let mut v: Vec<String> = langs.iter().map(|l| bcp47(l)).collect();
        for extra in ["en-US", "ru-RU"] {
            if !v.iter().any(|x| x == extra) {
                v.push(extra.into());
            }
        }
        v
    }
}

pub struct StubOcr {
    pub text: String,
    pub confidence: Option<f32>,
    pub fail: bool,
}

impl StubOcr {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.into(),
            confidence: Some(0.95),
            fail: false,
        }
    }
}

impl Ocr for StubOcr {
    fn available(&self) -> bool {
        true
    }
    fn name(&self) -> &'static str {
        "stub"
    }
    fn recognize_image(&self, _: &Path, _: &[String]) -> Result<OcrOutput> {
        if self.fail {
            return Err(AppError::new(ErrorCode::OcrFailed).with_detail("stub failure"));
        }
        Ok(OcrOutput {
            text: self.text.clone(),
            confidence: self.confidence,
        })
    }
    fn recognize_pdf_page(&self, _: &Path, page: usize, _: &[String]) -> Result<OcrOutput> {
        if self.fail {
            return Err(AppError::new(ErrorCode::OcrFailed).with_detail("stub failure"));
        }
        Ok(OcrOutput {
            text: format!("{} (page {})", self.text, page + 1),
            confidence: self.confidence,
        })
    }
}
