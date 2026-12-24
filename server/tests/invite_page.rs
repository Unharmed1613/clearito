//! The page behind an invitation link.

mod common;

use common::Server;

fn page(s: &Server, language: &str) -> (u16, ureq::http::HeaderMap, String) {
    let url = s.url.replace("/v1", "/i");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let mut answer = agent
        .get(&url)
        .header("Accept-Language", language)
        .call()
        .unwrap();
    let text = answer.body_mut().read_to_string().unwrap();
    (answer.status().as_u16(), answer.headers().clone(), text)
}

#[test]
fn speaks_two_languages() {
    let s = Server::start();
    for language in ["de", "de-AT,en;q=0.5", "DE-de"] {
        let (status, _, text) = page(&s, language);
        assert_eq!(status, 200);
        assert!(text.contains("<html lang=\"de\""), "{language}");
        assert!(text.contains("Du wurdest zu clearito eingeladen."));
        assert!(text.contains("tippe den Link danach noch einmal an"));
        assert!(text.contains("clearito ist noch nicht veröffentlicht."));
    }
    for language in ["", "en", "fr,de;q=0.5", "deu"] {
        let (status, _, text) = page(&s, language);
        assert_eq!(status, 200);
        assert!(text.contains("<html lang=\"en\""), "{language}");
        assert!(text.contains("clearito has not been released yet."));
    }
}

#[test]
fn loads_nothing_else() {
    let s = Server::start();
    for language in ["de", "en"] {
        let (_, headers, text) = page(&s, language);
        let text = text.to_lowercase();
        for forbidden in [
            "<script", "http", "src=", "url(", "@import", "<form", "<link",
        ] {
            assert!(!text.contains(forbidden), "{forbidden}");
        }
        for (name, value) in [
            ("content-type", "text/html; charset=utf-8"),
            (
                "content-security-policy",
                "default-src 'none'; style-src 'unsafe-inline'",
            ),
            ("referrer-policy", "no-referrer"),
            ("cache-control", "no-store"),
        ] {
            assert_eq!(headers[name], value);
        }
        assert!(!headers.contains_key("set-cookie"));
        assert!(text.contains("prefers-color-scheme"));
    }
}
