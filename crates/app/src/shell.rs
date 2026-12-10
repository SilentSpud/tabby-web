//! The HTML document around the app: the same title and meta tags as the Angular `index.html`.
use leptos::prelude::*;
use leptos_meta::MetaTags;

use crate::App;

// Literal attributes keep these on Leptos's static-HTML path, which accepts `property`
pub fn shell(options: LeptosOptions) -> impl IntoView {
    // The browser takes its locale from `lang`, so hydration renders what the server did
    #[cfg(feature = "ssr")]
    let lang = crate::i18n::provide();
    #[cfg(not(feature = "ssr"))]
    let lang = crate::i18n::current();
    // The bridge loads the terminal from here (bridge/README.md); absent, from this origin
    #[cfg(feature = "ssr")]
    let app_origin = use_context::<std::sync::Arc<crate::api::backend::Backend>>()
        .and_then(|b| b.app_origin().map(str::to_owned))
        .map(|origin| view! { <meta name="tabby-app-origin" content=origin /> });
    #[cfg(not(feature = "ssr"))]
    let app_origin: Option<()> = None;
    view! {
        <!DOCTYPE html>
        <html lang=lang>
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="initial-scale=1, minimal-ui, shrink-to-fit=no" />
                <link rel="icon" type="image/png" href="/favicon.png" />
                <meta name="title" content="Tabby - a terminal for a more modern age" />
                <meta name="description" content="Tabby is a free and open source SSH, local and Telnet terminal with everything you'll ever need." />
                <meta property="og:type" content="website" />
                <meta property="og:title" content="Tabby - a terminal for a more modern age" />
                <meta property="og:description" content="Tabby is a free and open source SSH, local and Telnet terminal with everything you'll ever need." />
                <meta property="og:image" content="https://user-images.githubusercontent.com/161476/126016449-a053012a-e322-48ed-a2ab-3ed4f3281465.png" />
                <meta property="twitter:card" content="summary_large_image" />
                <meta property="twitter:title" content="Tabby - a terminal for a more modern age" />
                <meta property="twitter:description" content="Tabby is a free and open source SSH, local and Telnet terminal with everything you'll ever need." />
                <meta property="twitter:image" content="https://user-images.githubusercontent.com/161476/126016449-a053012a-e322-48ed-a2ab-3ed4f3281465.png" />
                <meta name="theme-color" content="#0c131b" />
                <link rel="preload" href="/fonts/source-sans-3-latin-400-normal.woff2" r#as="font" r#type="font/woff2" crossorigin="" />
                <link rel="stylesheet" href="/pkg/tabby-web.css" />
                {app_origin}
                <script type="module" src="/bridge/bridge.js"></script>
                <AutoReload options=options.clone() />
                <HydrationScripts options />
                <MetaTags />
            </head>
            <body>
                <App />
            </body>
        </html>
    }
}
