use typst::foundations::Bytes;
use typst::text::{Coverage, Font, FontInfo};
use typst_kit::fonts::{FontSource, FontStore};

use std::sync::{Arc, OnceLock};

/// An explicit collection of fonts available while rendering a Typst Project.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone)]
pub struct FontSet {
    source: FontSetSource,
    // A deserialized environment must never opt the host into font discovery.
    #[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
    #[cfg_attr(feature = "serde", serde(skip))]
    system: bool,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    fallbacks: Vec<Arc<[u8]>>,
    #[cfg_attr(feature = "serde", serde(skip, default = "empty_font_store_cache"))]
    store: Arc<OnceLock<FontStore>>,
}

impl FontSet {
    fn new(source: FontSetSource) -> Self {
        Self {
            source,
            #[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
            system: false,
            fallbacks: Vec::new(),
            store: empty_font_store_cache(),
        }
    }

    /// Use the fonts bundled with Typst.
    ///
    /// This is the default Font Set when the `bundled-fonts` feature is enabled.
    #[cfg(feature = "bundled-fonts")]
    pub fn bundled() -> Self {
        Self::new(FontSetSource::Bundled)
    }

    /// Create a Font Set with no fonts.
    pub fn empty() -> Self {
        Self::new(FontSetSource::Files(Arc::default()))
    }

    /// Create a Font Set from explicit font file bytes.
    ///
    /// Each file may contain one or more fonts. Files that Typst cannot parse as fonts contribute
    /// no fonts to the set.
    pub fn from_font_files<I, B>(font_files: I) -> Self
    where
        I: IntoIterator<Item = B>,
        B: Into<Vec<u8>>,
    {
        Self::empty().with_font_files(font_files)
    }

    /// Create a Font Set from bundled Typst fonts plus explicit font file bytes.
    #[cfg(feature = "bundled-fonts")]
    pub fn bundled_plus_font_files<I, B>(font_files: I) -> Self
    where
        I: IntoIterator<Item = B>,
        B: Into<Vec<u8>>,
    {
        Self::bundled().with_font_files(font_files)
    }

    /// Discover native system fonts on first use, after bundled fonts and before
    /// explicit files. This local opt-in is never serialized or enabled by default.
    #[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
    pub fn with_system_fonts(mut self) -> Self {
        if !self.system {
            self.system = true;
            self.store = empty_font_store_cache();
        }
        self
    }

    /// Add last-resort faces. For automatic fallback they advertise only glyphs
    /// missing from regular faces; explicit family selection uses the full font.
    pub fn with_fallback_font_files<I, B>(mut self, files: I) -> Self
    where
        I: IntoIterator<Item = B>,
        B: Into<Vec<u8>>,
    {
        self.fallbacks
            .extend(files.into_iter().map(|file| Arc::<[u8]>::from(file.into())));
        self.store = empty_font_store_cache();
        self
    }

    /// Add explicit font file bytes to this Font Set.
    pub fn with_font_files<I, B>(self, font_files: I) -> Self
    where
        I: IntoIterator<Item = B>,
        B: Into<Vec<u8>>,
    {
        let additional = font_files
            .into_iter()
            .map(|font| Arc::<[u8]>::from(font.into()))
            .collect::<Vec<_>>();
        if additional.is_empty() {
            return self;
        }

        let source = match self.source {
            #[cfg(feature = "bundled-fonts")]
            FontSetSource::Bundled => FontSetSource::BundledPlusFiles(additional.into()),
            FontSetSource::Files(files) => FontSetSource::Files(
                files
                    .iter()
                    .cloned()
                    .chain(additional)
                    .collect::<Vec<_>>()
                    .into(),
            ),
            #[cfg(feature = "bundled-fonts")]
            FontSetSource::BundledPlusFiles(files) => FontSetSource::BundledPlusFiles(
                files
                    .iter()
                    .cloned()
                    .chain(additional)
                    .collect::<Vec<_>>()
                    .into(),
            ),
        };

        Self {
            source,
            store: empty_font_store_cache(),
            ..self
        }
    }

    /// Build a lazily-loading typst-kit font store for this Font Set.
    ///
    /// Face metadata is parsed eagerly (it feeds the `FontBook`), but full fonts load
    /// on first use through the store's slots.
    pub(crate) fn font_store(&self) -> &FontStore {
        self.store.get_or_init(|| {
            let mut store = FontStore::new();

            #[cfg(feature = "bundled-fonts")]
            if !matches!(self.source, FontSetSource::Files(_)) {
                store.extend(typst_kit::fonts::embedded());
            }
            #[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
            if self.system {
                store.extend(typst_kit::fonts::system());
            }
            let files: &[Arc<[u8]>] = match &self.source {
                FontSetSource::Files(files) => files,
                #[cfg(feature = "bundled-fonts")]
                FontSetSource::Bundled => &[],
                #[cfg(feature = "bundled-fonts")]
                FontSetSource::BundledPlusFiles(files) => files,
            };
            extend_with_font_files(&mut store, files, None);
            if !self.fallbacks.is_empty() {
                // Typst ranks fallback by similarity, not just insertion order.
                let covered = store
                    .book()
                    .families()
                    .flat_map(|(_, ids)| ids)
                    .flat_map(|id| store.book().info(id).unwrap().coverage.iter())
                    .collect();
                extend_with_font_files(&mut store, &self.fallbacks, Some(&covered));
            }

            store
        })
    }

    #[cfg_attr(not(feature = "pack"), allow(dead_code))]
    pub(crate) fn container_files_where(
        &self,
        mut predicate: impl FnMut(&[u8]) -> bool,
    ) -> Vec<Vec<u8>> {
        let store = self.font_store();
        let mut seen = std::collections::HashSet::new();
        let mut files = Vec::new();
        let mut index = 0;
        while store.book().info(index).is_some() {
            let font = store.font(index);
            index += 1;
            let Some(font) = font else { continue };
            let identity = typst::utils::hash128(font.data());
            if seen.insert(identity) && predicate(font.data()) {
                files.push(font.data().to_vec());
            }
        }
        files
    }
}

impl std::fmt::Debug for FontSet {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = formatter.debug_struct("FontSet");
        #[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
        debug.field("system", &self.system);
        debug
            .field("source", &self.source)
            .field("fallbacks", &self.fallbacks.len())
            .finish()
    }
}

impl PartialEq for FontSet {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
        if self.system != other.system {
            return false;
        }
        self.source == other.source && self.fallbacks == other.fallbacks
    }
}

impl Eq for FontSet {}

fn empty_font_store_cache() -> Arc<OnceLock<FontStore>> {
    Arc::new(OnceLock::new())
}

impl Default for FontSet {
    fn default() -> Self {
        #[cfg(feature = "bundled-fonts")]
        return Self::bundled();

        #[cfg(not(feature = "bundled-fonts"))]
        Self::empty()
    }
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, Eq, PartialEq)]
enum FontSetSource {
    #[cfg(feature = "bundled-fonts")]
    Bundled,
    Files(Arc<[Arc<[u8]>]>),
    #[cfg(feature = "bundled-fonts")]
    BundledPlusFiles(Arc<[Arc<[u8]>]>),
}

fn extend_with_font_files(
    store: &mut FontStore,
    font_files: &[Arc<[u8]>],
    covered: Option<&std::collections::HashSet<u32>>,
) {
    for data in font_files {
        let bytes = Bytes::new(Arc::clone(data));
        for (index, mut info) in FontInfo::iter(data.as_ref()).enumerate() {
            if let Some(covered) = covered {
                info.coverage = Coverage::from_vec(
                    info.coverage
                        .iter()
                        .filter(|c| !covered.contains(c))
                        .collect(),
                );
            }
            store.push((
                BytesFace {
                    bytes: bytes.clone(),
                    index: index as u32,
                },
                info,
            ));
        }
    }
}

/// One face of an in-memory font file, loaded on first use.
struct BytesFace {
    bytes: Bytes,
    index: u32,
}

impl FontSource for BytesFace {
    fn load(&self) -> Option<Font> {
        Font::new(self.bytes.clone(), self.index)
    }
}

#[cfg(test)]
mod tests {
    use super::{FontSet, FontSetSource};
    use std::sync::Arc;

    #[test]
    fn adding_no_font_files_preserves_the_font_set() {
        let font_set = FontSet::default();

        assert_eq!(
            font_set.clone().with_font_files(Vec::<Vec<u8>>::new()),
            font_set
        );
    }

    #[test]
    fn explicit_font_files_survive_cheap_font_set_clones() {
        let font = typst_assets::fonts()
            .next()
            .expect("the test font feature should provide a font")
            .to_vec();
        let font_set = FontSet::empty().with_font_files([font]);
        let cloned = font_set.clone();

        let (files, cloned_files) = match (&font_set.source, &cloned.source) {
            (FontSetSource::Files(files), FontSetSource::Files(cloned_files)) => {
                (files, cloned_files)
            }
            #[cfg(feature = "bundled-fonts")]
            _ => panic!("an empty Font Set extended with files should remain file-backed"),
        };

        assert!(Arc::ptr_eq(files, cloned_files));
        assert!(std::ptr::eq(font_set.font_store(), cloned.font_store()));
        assert!(font_set.font_store().book().info(0).is_some());
    }

    #[test]
    fn fallback_coverage_tracks_regular_fonts_added_later() {
        let file = |family: &str| {
            typst_assets::fonts()
                .find(|data| typst::text::FontInfo::iter(data).any(|info| info.family == family))
                .unwrap()
        };
        let fallback = FontSet::empty().with_fallback_font_files([file("DejaVu Sans Mono")]);
        assert!(
            fallback
                .font_store()
                .book()
                .info(0)
                .unwrap()
                .coverage
                .contains('A' as u32)
        );

        let fonts = fallback.with_font_files([file("Libertinus Serif")]);
        let store = fonts.font_store();
        let book = store.book();
        let regular = book.info(0).unwrap();
        let last = book.select("dejavu sans mono", Default::default()).unwrap();
        let full = store.font(last).unwrap();
        let advertised = &book.info(last).unwrap().coverage;
        assert_eq!(regular.family, "Libertinus Serif");
        assert!(full.info().coverage.contains('A' as u32));
        assert!(!advertised.contains('A' as u32));
        let gap = full
            .info()
            .coverage
            .iter()
            .find(|&c| !regular.coverage.contains(c))
            .unwrap();
        assert!(advertised.contains(gap));
    }

    #[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
    #[test]
    fn native_fonts_require_opt_in_and_precede_explicit_files() {
        let base = FontSet::default();
        let bundled = base
            .font_store()
            .book()
            .families()
            .map(|(_, ids)| ids.count())
            .sum::<usize>();
        #[cfg(not(feature = "bundled-fonts"))]
        assert_eq!(bundled, 0);
        #[cfg(feature = "bundled-fonts")]
        assert_eq!(bundled, typst_kit::fonts::embedded().count());

        let explicit = typst_assets::fonts().next().unwrap();
        let fonts = base.with_font_files([explicit]).with_system_fonts();
        let store = fonts.font_store();
        let system: Vec<_> = typst_kit::fonts::system().map(|(_, info)| info).collect();
        for (index, info) in system.iter().enumerate() {
            assert_eq!(store.book().info(bundled + index), Some(info));
        }
        assert_eq!(
            &store.font(bundled + system.len()).unwrap().data()[..],
            explicit
        );
    }
}
