//! Scrapes https://www.youtube.com/tv (the page the LG/Samsung YouTube app is built on) for the
//! values every later request needs: the TV OAuth client id/secret, the current TVHTML5 client
//! version, the InnerTube API key and a visitorData blob. One request bootstraps everything, so a
//! YouTube-side rotation of any of these is picked up automatically.

use anyhow::Result;
use regex::Regex;

pub const TV_UA: &str = "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/25.lts.30.1034943-gold (unlike Gecko), Unknown_TV_Unknown_0/Unknown (Unknown, Unknown)";

// Fallbacks (values observed in Nov 2026) in case the page layout changes.
const FALLBACK_CLIENT_ID: &str = "861556708454-d6dlm3lh05idd8npek18k6be8ba3oc68.apps.googleusercontent.com";
const FALLBACK_CLIENT_SECRET: &str = "SboVhoG9s0rNafixCSGGKXAT";
const FALLBACK_TV_VERSION: &str = "7.20261110.12.00";

#[derive(Debug, Clone)]
pub struct TvConfig {
    pub client_id: String,
    pub client_secret: String,
    pub tv_client_version: String,
    pub visitor_data: Option<String>,
    pub scraped: bool,
    /// The TV player script (`/s/player/<id>/tv-player-ias.vflset/tv-player-ias.js`): its
    /// functions answer the stream URLs' challenges (`crate::jsc`).
    pub player_url: Option<String>,
}

pub fn fetch(http: &reqwest::blocking::Client) -> Result<TvConfig> {
    let html = http
        .get("https://www.youtube.com/tv")
        .header("User-Agent", TV_UA)
        .send()?
        .error_for_status()?
        .text()?;
    Ok(parse(&html))
}

/// Where [`fetch_keeping_visitor`] keeps the cookies youtube.com/tv set.
pub const VISITOR_FILE: &str = "visitor_cookies.txt";

/// [`fetch`], keeping the same visitor between starts: the cookies youtube.com/tv set last time
/// go with the request, so its visitorData names the same visitor. Signed out, YouTube's Home
/// recommends from what that visitor watched (#69, as SmartTube's AppServiceCore); with a new
/// visitor on every start it stays empty.
pub fn fetch_keeping_visitor(http: &reqwest::blocking::Client) -> Result<TvConfig> {
    let path = crate::paths::data_file(VISITOR_FILE);
    let saved = std::fs::read_to_string(&path).unwrap_or_default();
    let mut req = http.get("https://www.youtube.com/tv").header("User-Agent", TV_UA);
    if !saved.trim().is_empty() {
        req = req.header("Cookie", saved.trim());
    }
    let resp = req.send()?.error_for_status()?;
    let set: Vec<String> =
        resp.headers().get_all(reqwest::header::SET_COOKIE).iter().filter_map(|v| v.to_str().ok()).map(str::to_string).collect();
    let kept = merge_cookies(&saved, &set);
    if kept != saved.trim() {
        if let Err(e) = crate::fsutil::write_private(&path, kept.as_bytes()) {
            eprintln!("[bootstrap] could not keep the visitor: {e:#}");
        }
    }
    Ok(parse(&resp.text()?))
}

/// Drops the kept visitor: the next [`fetch_keeping_visitor`] starts a new one. For a visitor
/// YouTube has started to answer with a bot check on every video (#70).
pub fn forget_visitor() {
    let _ = std::fs::remove_file(crate::paths::data_file(VISITOR_FILE));
}

/// The `Cookie` header `saved` updated with a response's `Set-Cookie` lines: each cookie set
/// replaces its old value, one set empty or already expired is dropped.
fn merge_cookies(saved: &str, set: &[String]) -> String {
    let mut jar: Vec<(String, String)> = saved
        .split(';')
        .filter_map(|c| c.trim().split_once('='))
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    for line in set {
        let mut parts = line.split(';');
        let Some((k, v)) = parts.next().and_then(|c| c.trim().split_once('=')) else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k.is_empty() {
            continue;
        }
        let expired = parts.any(|a| {
            let a = a.trim().to_ascii_lowercase();
            a == "max-age=0" || a.starts_with("max-age=-") || a.starts_with("expires=") && a.contains("1970")
        });
        jar.retain(|(name, _)| name != k);
        if !v.is_empty() && !expired {
            jar.push((k.to_string(), v.to_string()));
        }
    }
    jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
}

pub fn parse(html: &str) -> TvConfig {
    let cap = |re: &str| -> Option<String> {
        Regex::new(re).ok()?.captures(html).map(|c| c[1].to_string())
    };
    let creds = Regex::new(r#"clientId:"([^"]+\.apps\.googleusercontent\.com)",\w+:"([^"]+)""#)
        .unwrap()
        .captures(html)
        .map(|c| (c[1].to_string(), c[2].to_string()));
    let scraped = creds.is_some();
    let (client_id, client_secret) = creds.unwrap_or_else(|| {
        (FALLBACK_CLIENT_ID.into(), FALLBACK_CLIENT_SECRET.into())
    });
    TvConfig {
        client_id,
        client_secret,
        // Can be e.g. "7.20261111.09.00-canary_experiment_7.20261110.12.00"; keep the first part.
        tv_client_version: cap(r#""clientName":"TVHTML5","clientVersion":"([0-9.]+)"#)
            .unwrap_or_else(|| FALLBACK_TV_VERSION.into()),
        visitor_data: cap(r#""visitorData":"([^"]+)""#),
        scraped,
        player_url: cap(r#"(/s/player/[0-9A-Za-z]+/[A-Za-z0-9_./-]*?\.js)"#).map(|u| u.replace("\\/", "/")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cookies_are_kept_and_updated() {
        let set = vec![
            "VISITOR_INFO1_LIVE=abc; Domain=.youtube.com; Expires=Sun, 13-Jun-2027 10:00:00 GMT; Path=/; Secure".to_string(),
            "YSC=new; Domain=.youtube.com; Path=/".to_string(),
            "__Secure-YEC=; Domain=.youtube.com; Expires=Wed, 01-Jan-1970 00:00:00 GMT; Path=/".to_string(),
            "OLD=; Max-Age=0".to_string(),
        ];
        let kept = super::merge_cookies("YSC=old; OLD=1; KEEP=x", &set);
        assert_eq!(kept, "KEEP=x; VISITOR_INFO1_LIVE=abc; YSC=new");
        assert_eq!(super::merge_cookies("", &[]), "");
        assert_eq!(super::merge_cookies("A=1; B=2", &[]), "A=1; B=2");
    }

    #[test]
    fn the_player_script_url_is_found() {
        let html = r#"<script src="/s/player/6b3d0364/tv-player-ias.vflset/tv-player-ias.js" nonce="x"></script><link href="/s/player/6b3d0364/tv-player.css">"#;
        assert_eq!(super::parse(html).player_url.as_deref(), Some("/s/player/6b3d0364/tv-player-ias.vflset/tv-player-ias.js"));
        assert_eq!(super::parse("<html></html>").player_url, None);
    }
}
