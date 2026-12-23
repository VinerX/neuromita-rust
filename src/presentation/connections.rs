use std::sync::Arc;

use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct ServerSnapshot {
    pub enabled: bool,
    pub bound_address: Option<std::net::SocketAddr>,
    pub running: bool,
    pub connected_clients: usize,
    pub accepted_connections: u64,
    pub last_error: Option<Arc<str>>,
}

#[derive(Clone)]
pub struct ConnectionsPresenter {
    updates: watch::Receiver<Arc<ServerSnapshot>>,
}

impl ConnectionsPresenter {
    pub(crate) fn new(updates: watch::Receiver<Arc<ServerSnapshot>>) -> Self {
        Self { updates }
    }

    pub fn snapshot(&self) -> Arc<ServerSnapshot> {
        Arc::clone(&self.updates.borrow())
    }

    pub fn observe(&self) -> watch::Receiver<Arc<ServerSnapshot>> {
        let mut updates = self.updates.clone();
        updates.borrow_and_update();
        updates
    }
}
