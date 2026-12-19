use crate::langpolicy::{engine_tag, primary, LANGS};

pub fn engine_codes() -> Vec<String> {
    LANGS.iter().map(|x| x.code.to_owned()).collect()
}

pub fn decoder_lang(langs: &[String]) -> String {
    match langs {
        [one] => engine_tag(one).map_or_else(|| "auto".into(), str::to_owned),
        _ => "auto".into(),
    }
}

pub fn normalize(codes: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in codes {
        let p = primary(c);
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

pub fn resolve(requested: Option<&[String]>, default: &[String], supported: &[String]) -> Vec<String> {
    let keep = |v: &[String]| -> Vec<String> {
        normalize(v)
            .into_iter()
            .filter(|c| supported.is_empty() || supported.iter().any(|s| s == c))
            .collect()
    };
    let mut r = requested.map(keep).unwrap_or_default();
    if r.is_empty() {
        r = keep(default);
    }
    if r.is_empty() {
        r = ["en".to_owned()]
            .into_iter()
            .filter(|c| supported.is_empty() || supported.contains(c))
            .chain(supported.first().cloned())
            .take(1)
            .collect();
    }
    r
}

pub fn system_default(locale: &str, supported: &[String]) -> Vec<String> {
    let sys = primary(locale);
    let ok = |c: &str| supported.is_empty() || supported.iter().any(|s| s == c);
    let mut v = Vec::new();
    if !sys.is_empty() && ok(&sys) {
        v.push(sys.clone());
    }
    if sys != "en" && ok("en") {
        v.push("en".into());
    }
    if v.is_empty() {
        v.push("en".into());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn decoder_lang_single_known_language_else_auto() {
        assert_eq!(decoder_lang(&s(&["ru"])), "ru-RU");
        assert_eq!(decoder_lang(&s(&["en"])), "en-US");
        assert_eq!(decoder_lang(&s(&["pl"])), "pl-PL");
        assert_eq!(decoder_lang(&s(&["ru", "en"])), "auto");
        assert_eq!(decoder_lang(&s(&["xx"])), "auto");
    }

    #[test]
    fn resolve_limits_to_engine_and_never_returns_empty() {
        let sup = s(&["ru", "en", "pl"]);
        assert_eq!(
            resolve(Some(&s(&["pl", "RU-ru", "pl", "xx"])), &s(&["en"]), &sup),
            s(&["pl", "ru"])
        );
        assert_eq!(resolve(None, &s(&["ru", "en"]), &sup), s(&["ru", "en"]));
        assert_eq!(resolve(Some(&s(&["xx"])), &s(&["ru"]), &sup), s(&["ru"]));
        assert_eq!(resolve(Some(&[]), &s(&["xx"]), &sup), s(&["en"]));
        assert_eq!(resolve(Some(&s(&["xx"])), &s(&["yy"]), &[]), s(&["xx"]));
    }

    #[test]
    fn system_default_is_system_plus_english() {
        let sup = engine_codes();
        assert_eq!(system_default("ru_RU.UTF-8", &sup), s(&["ru", "en"]));
        assert_eq!(system_default("en-US", &sup), s(&["en"]));
        assert_eq!(system_default("de", &sup), s(&["de", "en"]));
        assert_eq!(system_default("sw-KE", &sup), s(&["en"]));
        assert_eq!(system_default("nb-NO", &sup), s(&["no", "en"]));
    }
}
