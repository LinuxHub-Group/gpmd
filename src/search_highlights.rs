//! Shared search results and per-frame highlighting for virtualized text elements.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{fill, rgba, App, Bounds, Hsla, Pixels, Window};
use mdview::theme::ThemeMode;

// The matcher may retain one extra hit as an overflow marker, never for display.
pub(crate) const MAX_HITS: usize = 250_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hit {
    pub(crate) id: u64,
    pub(crate) start: u32,
    pub(crate) end: u32,
}

impl Hit {
    pub(crate) fn block(self) -> usize {
        (self.id >> 24) as usize
    }

    pub(crate) fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

type RevealHandler = Rc<dyn Fn(Bounds<Pixels>, &mut App)>;

/// Immutable per-frame snapshot, independent of syntax and inline style caches.
#[derive(Clone)]
pub(crate) struct SearchHighlights {
    hits: Arc<Vec<Hit>>,
    active: usize,
    normal: Hsla,
    selected: Hsla,
    on_reveal: Option<RevealHandler>,
}

impl SearchHighlights {
    pub(crate) fn new(hits: Arc<Vec<Hit>>, active: usize, mode: ThemeMode) -> Self {
        let (normal, selected) = match mode {
            ThemeMode::Light => (0xffda4488, 0xff9133cc),
            ThemeMode::Dark => (0xffdd443f, 0xff953580),
        };
        Self {
            hits,
            active,
            normal: rgba(normal).into(),
            selected: rgba(selected).into(),
            on_reveal: None,
        }
    }

    pub(crate) fn on_reveal(
        mut self,
        handler: impl Fn(Bounds<Pixels>, &mut App) + 'static,
    ) -> Self {
        self.on_reveal = Some(Rc::new(handler));
        self
    }

    pub(crate) fn ranges(&self, id: u64) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
        let first = self.hits.partition_point(|h| h.id < id);
        self.hits
            .iter()
            .enumerate()
            .take(MAX_HITS)
            .skip(first)
            .take_while(move |(_, h)| h.id == id)
            .map(|(i, h)| (h.range(), i == self.active))
    }

    pub(crate) fn paint(
        &self,
        rect: Bounds<Pixels>,
        active: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.paint_quad(fill(rect, if active { self.selected } else { self.normal }));
        if active {
            if let Some(on_reveal) = &self.on_reveal {
                on_reveal(rect, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_element_ranges_preserve_global_active_index_and_share_hits() {
        let hit = |id, start| Hit {
            id,
            start,
            end: start + 3,
        };
        let hits = Arc::new(vec![hit(1, 0), hit(3, 1), hit(3, 4), hit(4, 0)]);
        let snapshot = SearchHighlights::new(Arc::clone(&hits), 2, ThemeMode::Dark);
        let element = snapshot.clone();
        assert!(Arc::ptr_eq(&hits, &element.hits));
        assert!(element.ranges(2).next().is_none());
        assert!(element.ranges(3).eq([(1..4, false), (4..7, true)]));
    }
}
