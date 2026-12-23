//! Single admission ledger for preset mutations and connection probes.
use neuromita::generation::{PresetId, preset_probe::ProbeModel};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Create,
    Select(PresetId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mutation {
    Save {
        id: PresetId,
        follow_up: Option<Target>,
    },
    Create,
    Delete(PresetId),
    Move(PresetId, i32),
    Activate(PresetId),
    Vision,
}
impl Mutation {
    fn matches_selection(self, selected: Option<PresetId>) -> bool {
        match self {
            Self::Save { id, .. } => selected == Some(id),
            Self::Create => selected.is_some(),
            _ => selected.is_none(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pending {
    Mutation(u64, Mutation),
    Probe(u64, PresetId),
}

#[derive(Default)]
pub(crate) struct PresetOperations {
    next_ticket: u64,
    pending: Option<Pending>,
    probe_epoch: u64,
    probe_result: Option<Result<Vec<ProbeModel>, String>>,
}
impl PresetOperations {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(crate) fn checking(&self) -> Option<u64> {
        match self.pending {
            Some(Pending::Probe(ticket, _)) => Some(ticket),
            _ => None,
        }
    }
    fn allocate(&mut self) -> Option<u64> {
        if self.busy() {
            return None;
        }
        self.next_ticket = self
            .next_ticket
            .checked_add(1)
            .expect("preset ticket exhausted");
        Some(self.next_ticket)
    }
    pub(crate) fn begin_mutation(&mut self, action: Mutation) -> Option<u64> {
        let ticket = self.allocate()?;
        self.pending = Some(Pending::Mutation(ticket, action));
        self.close_probe();
        Some(ticket)
    }
    pub(crate) fn begin_probe(&mut self, id: PresetId) -> Option<u64> {
        let ticket = self.allocate()?;
        self.pending = Some(Pending::Probe(ticket, id));
        self.close_probe();
        Some(ticket)
    }
    pub(crate) fn take_mutation(
        &mut self,
        ticket: u64,
        outcome: Result<Option<PresetId>, ()>,
    ) -> Option<Mutation> {
        let Some(Pending::Mutation(expected, action)) = self.pending else {
            return None;
        };
        if expected != ticket || outcome.is_ok_and(|selected| !action.matches_selection(selected)) {
            return None;
        }
        self.pending = None;
        Some(action)
    }
    pub(crate) fn take_probe(&mut self, ticket: u64) -> Option<PresetId> {
        let Some(Pending::Probe(expected, id)) = self.pending else {
            return None;
        };
        if ticket != expected {
            return None;
        }
        self.pending = None;
        Some(id)
    }
    pub(crate) fn cancel_probe(&mut self) -> Option<u64> {
        let ticket = self.checking();
        if ticket.is_some() {
            self.pending = None;
        }
        self.close_probe();
        ticket
    }
    pub(crate) fn reject_dispatch(&mut self, ticket: u64) {
        if self.pending.is_some_and(|p| match p {
            Pending::Mutation(t, _) | Pending::Probe(t, _) => t == ticket,
        }) {
            self.pending = None;
        }
    }
    pub(crate) fn interrupt(&mut self) {
        self.pending = None;
        self.close_probe();
    }
    pub(crate) fn probe_epoch(&self) -> u64 {
        self.probe_epoch
    }
    pub(crate) fn probe_result(&self) -> Option<&Result<Vec<ProbeModel>, String>> {
        self.probe_result.as_ref()
    }
    pub(crate) fn close_probe(&mut self) {
        self.probe_epoch = self
            .probe_epoch
            .checked_add(1)
            .expect("preset probe epoch exhausted");
        self.probe_result = None;
    }
    pub(crate) fn show_probe(&mut self, result: Result<Vec<ProbeModel>, String>) {
        self.close_probe();
        self.probe_result = Some(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutation_and_probe_share_one_slot_and_distinct_receipt_paths() {
        let mut owner = PresetOperations::default();
        let ticket = owner.begin_probe(PresetId(1)).unwrap();
        assert_eq!(owner.begin_mutation(Mutation::Create), None);
        assert_eq!(owner.take_mutation(ticket, Ok(Some(PresetId(2)))), None);
        assert_eq!(owner.take_probe(ticket + 1), None);
        assert_eq!(owner.take_probe(ticket), Some(PresetId(1)));
        assert_eq!(owner.take_probe(ticket), None);
        let next = owner.begin_mutation(Mutation::Create).unwrap();
        assert!(next > ticket);
        assert_eq!(owner.take_probe(next), None);
        assert_eq!(owner.take_mutation(next, Ok(None)), None);
        assert_eq!(
            owner.take_mutation(next, Ok(Some(PresetId(2)))),
            Some(Mutation::Create)
        );
        assert!(!owner.busy());
    }

    #[test]
    fn save_receipt_is_bound_to_admitted_identity_and_follow_up() {
        let mut owner = PresetOperations::default();
        let action = Mutation::Save {
            id: PresetId(7),
            follow_up: Some(Target::Select(PresetId(9))),
        };
        let ticket = owner.begin_mutation(action).unwrap();
        assert_eq!(owner.take_mutation(ticket, Ok(Some(PresetId(8)))), None);
        assert_eq!(owner.cancel_probe(), None);
        assert_eq!(
            owner.take_mutation(ticket, Ok(Some(PresetId(7)))),
            Some(action)
        );
        assert_eq!(owner.take_mutation(ticket, Err(())), None);
    }

    #[test]
    fn cancellation_and_disconnect_do_not_reuse_tickets_or_result_scopes() {
        let mut owner = PresetOperations::default();
        let old = owner.begin_probe(PresetId(1)).unwrap();
        assert_eq!(owner.cancel_probe(), Some(old));
        let new = owner.begin_probe(PresetId(1)).unwrap();
        owner.reject_dispatch(old);
        assert_eq!(owner.checking(), Some(new));
        assert_eq!(owner.take_probe(old), None);
        assert_eq!(owner.take_probe(new), Some(PresetId(1)));
        owner.show_probe(Ok(vec![]));
        let epoch = owner.probe_epoch();
        owner.interrupt();
        assert!(owner.probe_result().is_none());
        owner.show_probe(Ok(vec![]));
        assert_ne!(owner.probe_epoch(), epoch);
        assert!(owner.begin_probe(PresetId(1)).unwrap() > new);
    }

    #[test]
    fn dispatch_rejection_and_failure_release_only_the_matching_mutation() {
        let mut owner = PresetOperations::default();
        let action = Mutation::Delete(PresetId(1));
        let old = owner.begin_mutation(action).unwrap();
        owner.reject_dispatch(old);
        let ticket = owner.begin_mutation(action).unwrap();
        owner.reject_dispatch(old);
        assert!(owner.busy());
        assert_eq!(owner.take_mutation(ticket, Err(())), Some(action));
        assert!(!owner.busy());
    }
}
