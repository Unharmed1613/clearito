//! What somebody sees who opens an invitation without having the app. The invitation itself stays in the
//! part of the link that a browser does not send.

use axum::http::HeaderMap;
use axum::http::header::{
    ACCEPT_LANGUAGE, CACHE_CONTROL, CONTENT_SECURITY_POLICY, HeaderName, REFERRER_POLICY,
};
use axum::response::Html;

const GERMAN: &str = include_str!("../assets/invite.de.html");
const ENGLISH: &str = include_str!("../assets/invite.en.html");

type Headers = [(HeaderName, &'static str); 3];

/// The language the browser names first decides.
fn wants_german(headers: &HeaderMap) -> bool {
    let languages = headers.get(ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok());
    let first = languages.unwrap_or_default().split([',', ';', '-']).next();
    first.is_some_and(|language| language.trim().eq_ignore_ascii_case("de"))
}

pub(crate) async fn show(headers: HeaderMap) -> (Headers, Html<&'static str>) {
    let page = if wants_german(&headers) {
        GERMAN
    } else {
        ENGLISH
    };
    let headers = [
        (
            CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'",
        ),
        (REFERRER_POLICY, "no-referrer"),
        (CACHE_CONTROL, "no-store"),
    ];
    (headers, Html(page))
}
