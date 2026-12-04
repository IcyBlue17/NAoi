use gpui_kit::{Hsla, RenderImage, Rgba};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

const MAX_MATH_CACHE_ENTRIES: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct MathCacheKey {
    latex: String,
    is_display: bool,
    color_rgba: u32,
    font_size_bits: u32,
    dpr_bits: u32,
}

/// Rasterized LaTeX formula and its logical pixel dimensions.
#[derive(Clone)]
pub(crate) struct CachedMath {
    pub(crate) image: Arc<RenderImage>,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

/// Bounded LRU cache of `ratex-gpui` rendered LaTeX formulas.
pub(crate) struct MathRenderCache {
    entries: HashMap<MathCacheKey, Option<CachedMath>>,
    order: VecDeque<MathCacheKey>,
}

impl Default for MathRenderCache {
    fn default() -> Self {
        Self::new()
    }
}

impl MathRenderCache {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub(crate) fn get_or_render(
        &mut self,
        latex: &str,
        is_display: bool,
        font_size: f32,
        dpr: f32,
        color: Hsla,
    ) -> Option<CachedMath> {
        let trimmed = latex.trim();
        if trimmed.is_empty() {
            return None;
        }

        let effective_font_size = if is_display {
            (font_size * 1.15).max(12.0)
        } else {
            font_size.max(10.0)
        };
        let effective_dpr = dpr.clamp(1.0, 4.0);

        let key = MathCacheKey {
            latex: trimmed.to_string(),
            is_display,
            color_rgba: pack_hsla_rgba(color),
            font_size_bits: effective_font_size.to_bits(),
            dpr_bits: effective_dpr.to_bits(),
        };

        if let Some(cached) = self.entries.get(&key).cloned() {
            self.touch(&key);
            return cached;
        }

        let rendered = ratex_gpui::render::render_latex(
            trimmed,
            effective_font_size,
            effective_dpr,
            color,
        )
        .map(|r| CachedMath {
            image: r.image,
            width: r.width.max(1.0),
            height: r.height.max(1.0),
        });

        self.insert(key, rendered.clone());
        rendered
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    fn touch(&mut self, key: &MathCacheKey) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key.clone());
    }

    fn insert(&mut self, key: MathCacheKey, value: Option<CachedMath>) {
        if !self.entries.contains_key(&key) {
            while self.entries.len() >= MAX_MATH_CACHE_ENTRIES {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    break;
                }
            }
            self.order.push_back(key.clone());
        } else {
            self.touch(&key);
        }
        self.entries.insert(key, value);
    }
}

fn pack_hsla_rgba(color: Hsla) -> u32 {
    let c: Rgba = color.into();
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 24) | (g << 16) | (b << 8) | a
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::rgb;

    #[test]
    fn ratex_renders_valid_latex_and_caches_result() {
        let mut cache = MathRenderCache::new();
        let color: Hsla = rgb(0x3B3530).into();

        let first = cache
            .get_or_render(r"E = mc^2", true, 17.0, 2.0, color)
            .expect("valid LaTeX should render");
        assert!(first.width > 0.0 && first.height > 0.0);
        assert_eq!(cache.len(), 1);

        let second = cache
            .get_or_render(r"E = mc^2", true, 17.0, 2.0, color)
            .expect("cached entry should hit");
        assert!(Arc::ptr_eq(&first.image, &second.image));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn ratex_falls_back_gracefully_on_invalid_or_empty_latex() {
        let mut cache = MathRenderCache::new();
        let color: Hsla = rgb(0x3B3530).into();

        assert!(cache.get_or_render("", false, 17.0, 2.0, color).is_none());
        assert!(
            cache
                .get_or_render(r"\frac{1}{", false, 17.0, 2.0, color)
                .is_none()
        );
        assert_eq!(cache.len(), 1);
    }
}
