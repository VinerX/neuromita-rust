//! The viewport owns portrait capacity, target offset, hover and animation state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PortraitRevision(u64);

#[derive(Clone, Copy, Debug)]
pub struct PortraitRead {
    pub revision: PortraitRevision,
    pub offset: usize,
    pub slots: Option<usize>,
    pub hover: Option<usize>,
    pub position: f32,
    pub moving: bool,
}

#[derive(Default)]
pub struct PortraitViewport {
    revision: u64,
    offset: usize,
    slots: Option<usize>,
    hover: Option<usize>,
    slide: Option<Slide>,
}

struct Slide {
    started: f64,
    from: f32,
    position: f32,
}

impl PortraitViewport {
    pub fn read(&self) -> PortraitRead {
        PortraitRead {
            revision: PortraitRevision(self.revision),
            offset: self.offset,
            slots: self.slots,
            hover: self.hover,
            position: self
                .slide
                .as_ref()
                .map_or(self.offset as f32, |slide| slide.position),
            moving: self.slide.is_some(),
        }
    }
    fn advance(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("portrait viewport revision exhausted");
    }
    pub fn retire(&mut self) {
        self.advance();
        self.slide = None;
        self.hover = None;
    }
    pub fn move_at(
        &mut self,
        revision: PortraitRevision,
        target: usize,
        animate: bool,
        now: f64,
    ) -> bool {
        if self.read().revision != revision {
            return false;
        }
        let from = self.read().position;
        self.advance();
        self.offset = target;
        self.hover = None;
        self.slide = (animate && from != target as f32).then_some(Slide {
            started: now,
            from,
            position: from,
        });
        true
    }
    pub fn layout_at(
        &mut self,
        revision: PortraitRevision,
        slots: usize,
        fallback_slots: usize,
        target: usize,
        now: f64,
    ) -> bool {
        if self.read().revision != revision || self.slots.unwrap_or(fallback_slots) == slots {
            return false;
        }
        self.slots = Some(slots);
        self.move_at(revision, target, false, now)
    }
    pub fn visible_at(
        &self,
        revision: PortraitRevision,
        index: usize,
        fallback_slots: usize,
    ) -> bool {
        let read = self.read();
        read.revision == revision
            && (read.position.floor() as usize
                ..read.position.ceil() as usize + read.slots.unwrap_or(fallback_slots))
                .contains(&index)
    }
    pub fn hover_at(
        &mut self,
        revision: PortraitRevision,
        index: usize,
        over: bool,
        fallback_slots: usize,
    ) -> bool {
        if self.read().revision != revision {
            return false;
        }
        let next = if over && self.visible_at(revision, index, fallback_slots) {
            Some(index)
        } else if !over && self.hover == Some(index) {
            None
        } else {
            return false;
        };
        if self.hover == next {
            return false;
        }
        self.hover = next;
        true
    }
    pub fn tick(&mut self, now: f64) -> bool {
        let Some(slide) = &mut self.slide else {
            return false;
        };
        let target = self.offset as f32;
        if slide.position == target {
            self.slide = None;
            return true;
        }
        let t = ((now - slide.started) / 0.18).clamp(0.0, 1.0) as f32;
        let eased = t * t * (3.0 - 2.0 * t);
        slide.position = if t >= 1.0 {
            target
        } else {
            slide.from + (target - slide.from) * eased
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_movement_revoke_old_publications() {
        let mut viewport = PortraitViewport::default();
        let first = viewport.read().revision;
        assert!(!viewport.layout_at(first, 4, 4, 0, 0.0));
        assert!(viewport.layout_at(first, 3, 4, 1, 0.0));
        assert!(!viewport.move_at(first, 0, false, 0.0));
        assert!(!viewport.hover_at(first, 1, true, 4));
        let current = viewport.read().revision;
        assert!(viewport.visible_at(current, 3, 4));
        assert!(!viewport.visible_at(current, 4, 4));
        assert!(viewport.hover_at(current, 3, true, 4));
        assert!(viewport.move_at(current, 2, false, 0.0));
        assert_eq!(viewport.read().hover, None);
        assert!(!viewport.visible_at(current, 3, 4));
    }

    #[test]
    fn animation_and_retirement_preserve_target_capacity() {
        let mut viewport = PortraitViewport::default();
        assert!(viewport.layout_at(viewport.read().revision, 3, 4, 0, 0.0));
        assert!(viewport.move_at(viewport.read().revision, 2, true, 0.0));
        let moving = viewport.read().revision;
        assert!(viewport.tick(0.09));
        assert!((viewport.read().position - 1.0).abs() < 0.001);
        assert!(viewport.tick(0.18));
        assert_eq!(viewport.read().position, 2.0);
        assert!(viewport.tick(0.19));
        assert!(!viewport.read().moving);
        viewport.retire();
        assert_eq!(viewport.read().offset, 2);
        assert_eq!(viewport.read().slots, Some(3));
        assert!(!viewport.move_at(moving, 0, false, 0.2));
    }
}
