//! Embedded static assets from `web/` compiled directly into the binary.

/// Embedded static asset with its MIME content type.
pub struct EmbeddedAsset {
    pub bytes: &'static [u8],
    pub content_type: &'static str,
}

/// Looks up an embedded `web/` asset by URL path (e.g., `"index.html"` or `"src/app.js"`).
#[must_use]
pub fn lookup_asset(path: &str) -> Option<EmbeddedAsset> {
    let normalized = path.trim_start_matches('/');
    let key = if normalized.is_empty() {
        "index.html"
    } else {
        normalized
    };

    let (bytes, content_type): (&'static [u8], &'static str) = match key {
        "index.html" => (
            include_bytes!("../../../web/index.html"),
            "text/html; charset=utf-8",
        ),
        "gallery.html" => (
            include_bytes!("../../../web/gallery.html"),
            "text/html; charset=utf-8",
        ),
        "styles/app.css" => (
            include_bytes!("../../../web/styles/app.css"),
            "text/css; charset=utf-8",
        ),
        "styles/base.css" => (
            include_bytes!("../../../web/styles/base.css"),
            "text/css; charset=utf-8",
        ),
        "styles/components.css" => (
            include_bytes!("../../../web/styles/components.css"),
            "text/css; charset=utf-8",
        ),
        "styles/gallery.css" => (
            include_bytes!("../../../web/styles/gallery.css"),
            "text/css; charset=utf-8",
        ),
        "styles/tokens.css" => (
            include_bytes!("../../../web/styles/tokens.css"),
            "text/css; charset=utf-8",
        ),
        "src/app.js" => (
            include_bytes!("../../../web/src/app.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/components.js" => (
            include_bytes!("../../../web/src/components.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/data.js" => (
            include_bytes!("../../../web/src/data.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/gallery.js" => (
            include_bytes!("../../../web/src/gallery.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/icons.js" => (
            include_bytes!("../../../web/src/icons.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/theme.js" => (
            include_bytes!("../../../web/src/theme.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/screens/history.js" => (
            include_bytes!("../../../web/src/screens/history.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/screens/progress.js" => (
            include_bytes!("../../../web/src/screens/progress.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/screens/result.js" => (
            include_bytes!("../../../web/src/screens/result.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/screens/review.js" => (
            include_bytes!("../../../web/src/screens/review.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/screens/states.js" => (
            include_bytes!("../../../web/src/screens/states.js"),
            "application/javascript; charset=utf-8",
        ),
        "src/screens/task.js" => (
            include_bytes!("../../../web/src/screens/task.js"),
            "application/javascript; charset=utf-8",
        ),
        "assets/fonts/AdwaitaMono-Regular.ttf" => (
            include_bytes!("../../../web/assets/fonts/AdwaitaMono-Regular.ttf"),
            "font/ttf",
        ),
        "assets/fonts/FiraSans-Bold.ttf" => (
            include_bytes!("../../../web/assets/fonts/FiraSans-Bold.ttf"),
            "font/ttf",
        ),
        "assets/fonts/FiraSans-Medium.ttf" => (
            include_bytes!("../../../web/assets/fonts/FiraSans-Medium.ttf"),
            "font/ttf",
        ),
        "assets/fonts/FiraSans-Regular.ttf" => (
            include_bytes!("../../../web/assets/fonts/FiraSans-Regular.ttf"),
            "font/ttf",
        ),
        "assets/fonts/FiraSans-SemiBold.ttf" => (
            include_bytes!("../../../web/assets/fonts/FiraSans-SemiBold.ttf"),
            "font/ttf",
        ),
        "assets/fonts/OFL.txt" => (
            include_bytes!("../../../web/assets/fonts/OFL.txt"),
            "text/plain; charset=utf-8",
        ),
        _ => return None,
    };

    Some(EmbeddedAsset {
        bytes,
        content_type,
    })
}
