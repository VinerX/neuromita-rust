//! Renderer callbacks hold a lease to one published scroll cell, not to the next mount.
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
pub struct ScrollLease<T: Copy>(Rc<Cell<Option<T>>>);
impl<T: Copy> ScrollLease<T> {
    pub fn read(&self) -> Option<T> {
        self.0.get()
    }
    pub fn identity(&self) -> *const Cell<Option<T>> {
        Rc::as_ptr(&self.0)
    }
    pub fn set(&self, value: T) {
        if self.read().is_some() {
            self.0.set(Some(value));
        }
    }
}

pub struct ScrollOwner<T: Copy>(ScrollLease<T>);
impl<T: Copy + Default> Default for ScrollOwner<T> {
    fn default() -> Self {
        Self(ScrollLease(Rc::new(Cell::new(Some(T::default())))))
    }
}
impl<T: Copy> ScrollOwner<T> {
    pub fn lease(&self) -> ScrollLease<T> {
        self.0.clone()
    }
    pub fn read(&self) -> T {
        self.0.read().expect("active scroll owner")
    }
    pub fn retire(&mut self) {
        let current = self.read();
        self.0.0.set(None);
        self.0 = ScrollLease(Rc::new(Cell::new(Some(current))));
    }
}
impl<T: Copy> Drop for ScrollOwner<T> {
    fn drop(&mut self) {
        self.0.0.set(None);
    }
}
