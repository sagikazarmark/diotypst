/// Standard font file names in `typst_assets::fonts()` order. The application
/// supplies the base path or maps each name to its own asset URL.
pub fn standard_font_names() -> impl Iterator<Item = &'static str> {
    include_str!("fonts.txt").lines()
}

/// Fetch font containers concurrently, returning bytes in the supplied order.
///
/// Pass the result to [`crate::FontSet::from_font_files`], or fetch optional
/// fallbacks separately. A failed request or unrecognized file identifies its
/// URL; no partial set is installed.
#[cfg(target_arch = "wasm32")]
pub async fn load_browser_fonts(
    urls: impl IntoIterator<Item = impl AsRef<str>>,
) -> Result<Vec<Vec<u8>>, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window().ok_or("browser window is unavailable")?;
    futures_util::future::try_join_all(urls.into_iter().map(|url| {
        let window = &window;
        async move {
            let url = url.as_ref();
            let fail = |error| format!("loading font {url} failed: {error:?}");
            let response = JsFuture::from(window.fetch_with_str(url))
                .await
                .map_err(fail)?
                .dyn_into::<web_sys::Response>()
                .map_err(fail)?;
            if !response.ok() {
                return Err(format!(
                    "font fetch for {url} returned HTTP {}",
                    response.status()
                ));
            }
            let buffer = JsFuture::from(response.array_buffer().map_err(fail)?)
                .await
                .map_err(fail)?;
            let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
            if typst::text::FontInfo::iter(&bytes).next().is_none() {
                return Err(format!("no readable font in {url}"));
            }
            Ok(bytes)
        }
    }))
    .await
}
