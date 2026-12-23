//! Identity and single-flight admission for one UI session.
use uuid::Uuid;

pub struct SessionSlot<T> {
    current: Option<(Uuid, T)>,
}

impl<T> Default for SessionSlot<T> {
    fn default() -> Self {
        Self { current: None }
    }
}

impl<T> SessionSlot<T> {
    pub fn open(&mut self, ticket: Uuid, value: T) {
        self.current = Some((ticket, value));
    }
    pub fn try_open(&mut self, value: T) -> Option<Uuid> {
        if !self.is_none() {
            return None;
        }
        let ticket = Uuid::new_v4();
        self.open(ticket, value);
        Some(ticket)
    }
    pub fn take(&mut self, ticket: Uuid) -> Option<T> {
        if self.at(ticket).is_none() {
            return None;
        }
        self.current.take().map(|(_, value)| value)
    }
    pub fn read(&self) -> Option<(Uuid, &T)> {
        self.current
            .as_ref()
            .map(|(ticket, value)| (*ticket, value))
    }
    pub fn as_ref(&self) -> Option<&T> {
        self.read().map(|(_, value)| value)
    }
    pub fn at(&self, ticket: Uuid) -> Option<&T> {
        self.read()
            .filter(|(id, _)| *id == ticket)
            .map(|(_, value)| value)
    }
    pub fn at_mut(&mut self, ticket: Uuid) -> Option<&mut T> {
        self.current
            .as_mut()
            .filter(|(id, _)| *id == ticket)
            .map(|(_, value)| value)
    }
    pub fn rebind(&mut self, old: Uuid, next: Uuid) -> bool {
        let Some((id, _)) = self.current.as_mut().filter(|(id, _)| *id == old) else {
            return false;
        };
        *id = next;
        true
    }
    pub fn is_none(&self) -> bool {
        self.current.is_none()
    }
    pub fn clear(&mut self) {
        self.current = None;
    }
    pub fn close(&mut self, ticket: Uuid) -> bool {
        if self.at(ticket).is_none() {
            return false;
        }
        self.clear();
        true
    }
    pub fn retain(&mut self, predicate: impl FnOnce(&T) -> bool) {
        if self.as_ref().is_some_and(|value| !predicate(value)) {
            self.clear();
        }
    }
}
