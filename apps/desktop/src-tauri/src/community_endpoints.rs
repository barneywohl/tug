use reqwest::Url;
use std::io;

const CATALOG: Option<&str> = option_env!("TUG_CATALOG_ORIGIN");
const UPDATE_FEED: Option<&str> = option_env!("TUG_UPDATE_FEED");

fn parse(input: &str, feed: bool) -> Option<Url> {
    if !(input.starts_with("https://") || input.starts_with("http://"))
        || input.chars().any(char::is_control)
    {
        return None;
    }
    let url = Url::parse(input).ok()?;
    let host = url.host_str()?;
    let loopback = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    if input.trim() != input
        || input.contains(['@', '\\'])
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return None;
    }
    if feed {
        (url.scheme() == "https" && url.path().ends_with("/latest.json")).then_some(url)
    } else {
        ((url.scheme() == "https" || (url.scheme() == "http" && loopback)) && url.path() == "/")
            .then_some(url)
    }
}

pub fn validate() -> io::Result<()> {
    for (name, value, feed) in [
        ("TUG_CATALOG_ORIGIN", CATALOG, false),
        ("TUG_UPDATE_FEED", UPDATE_FEED, true),
    ] {
        if value.is_some_and(|input| parse(input, feed).is_none()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("Invalid {name}")));
        }
    }
    Ok(())
}

pub fn catalog() -> Option<Url> {
    CATALOG.and_then(|input| parse(input, false))
}

pub fn update_feed() -> Option<&'static str> {
    UPDATE_FEED.filter(|input| parse(input, true).is_some())
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn catalog_accepts_https_or_http_loopback() {
        assert!(parse("https://catalog.example", false).is_some());
        assert!(parse("http://127.0.0.1:3000/", false).is_some());
        assert!(parse("http://catalog.example", false).is_none());
        assert!(parse("https://catalog.example/path", false).is_none());
    }

    #[test]
    fn feed_requires_a_clean_https_latest_json() {
        assert!(parse("https://huggingbay.xyz/desktop/latest.json", true).is_some());
        assert!(parse("https://localhost:3000/latest.json", true).is_some());
        assert!(parse("https://updates.example/tug/latest.json", true).is_some());
        for invalid in [
            "http://localhost:3000/latest.json",
            "https://updates.example/latest.json?token=fixture",
            "https://user@updates.example/latest.json",
            "https://updates.example/index.json",
            "https:updates.example/latest.json",
        ] {
            assert!(parse(invalid, true).is_none());
        }
    }
}
