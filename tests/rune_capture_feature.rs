//! The actual capture UI owner and desktop contracts, without a renderer or runtime.
#[allow(dead_code, unused_imports)]
#[path = "../src/bin/desktop-common"]
mod desktop_common {
    pub mod contracts;
}

mod desktop {
    mod capture {
        include!("../src/bin/neuromita-rune/features/capture/owner.rs");
    }

    use crate::desktop_common::contracts::{ChatOrigin, capture::View};
    use capture::{CaptureFeature, Observation};
    use neuromita::character::CharacterId;
    use std::sync::Arc;
    use uuid::Uuid;

    fn origin(revision: u64) -> ChatOrigin {
        ChatOrigin {
            character: CharacterId::Crazy,
            selection_revision: revision,
        }
    }

    fn view(preview: Option<(Uuid, ChatOrigin)>, busy: bool, status: &str) -> View {
        View {
            available: true,
            cameras: vec!["Camera".into()],
            camera_ids: vec!["id".into()],
            camera_inventory: Uuid::nil(),
            busy,
            frames: Arc::from([]),
            preview_id: preview.map(|v| v.0),
            preview_origin: preview.map(|v| v.1),
            status: status.into(),
        }
    }

    #[test]
    fn observations_neither_acknowledge_commands_nor_invalidate_unrelated_actions() {
        let mut feature = CaptureFeature::default();
        let owner = origin(1);
        assert_eq!(
            feature.observe(view(None, false, "initial"), Some(owner)),
            Observation::Changed {
                preview_changed: false
            }
        );
        let ticket = Uuid::new_v4();
        feature.record_dispatch(ticket, owner);
        let action = feature.action_revision();
        assert_eq!(
            feature.observe(view(None, false, "ready"), Some(owner)),
            Observation::Changed {
                preview_changed: false
            }
        );
        assert_eq!(feature.action_revision(), action);
        assert_eq!(
            feature.observe(view(None, false, "ready"), Some(owner)),
            Observation::Unchanged
        );
        assert!(feature.busy());
        assert!(!feature.finish(ticket, origin(2)));
        assert!(!feature.finish(Uuid::new_v4(), owner));
        assert_eq!(feature.action_revision(), action);
        assert!(feature.finish(ticket, owner));
        assert!(!feature.busy());
        assert_ne!(feature.action_revision(), action);
        assert!(!feature.finish(ticket, owner));
    }

    #[test]
    fn cancellation_supersedes_original_ticket_and_rejects_late_receipt() {
        let mut feature = CaptureFeature::default();
        let owner = origin(1);
        let first = Uuid::new_v4();
        let cancel = Uuid::new_v4();
        feature.record_dispatch(first, owner);
        let old_action = feature.action_revision();
        feature.record_dispatch(cancel, owner);
        assert_ne!(feature.action_revision(), old_action);
        assert!(!feature.finish(first, owner));
        assert!(feature.busy());
        assert!(feature.finish(cancel, owner));
        let second = Uuid::new_v4();
        feature.record_dispatch(second, owner);
        assert!(!feature.finish(cancel, owner));
        assert!(feature.busy());
    }

    #[test]
    fn foreign_preview_is_rejected_without_changing_shared_inventory_or_generation() {
        let mut feature = CaptureFeature::default();
        let owner = origin(1);
        feature.observe(view(None, false, "current"), Some(owner));
        let revision = feature.action_revision();
        let preview = Uuid::new_v4();
        assert_eq!(
            feature.observe(
                view(Some((preview, origin(2))), true, "foreign"),
                Some(owner)
            ),
            Observation::Unchanged
        );
        assert_eq!(feature.view().unwrap().status, "current");
        assert_eq!(feature.action_revision(), revision);
        assert!(!feature.has_preview());
        assert_eq!(
            feature.observe(view(Some((preview, owner)), false, "preview"), Some(owner)),
            Observation::Changed {
                preview_changed: true
            }
        );
        assert!(feature.has_preview());
        assert_eq!(feature.view().unwrap().preview_id, Some(preview));
        let before = feature.action_revision();
        assert_eq!(
            feature.observe(view(None, false, "cleared"), Some(owner)),
            Observation::Changed {
                preview_changed: true
            }
        );
        assert_ne!(feature.action_revision(), before);
        assert!(!feature.has_preview());
    }

    #[test]
    fn selection_retains_idle_inventory_but_retires_preview_and_receipts() {
        let mut feature = CaptureFeature::default();
        let owner = origin(1);
        feature.observe(view(None, false, "inventory"), Some(owner));
        let ticket = Uuid::new_v4();
        feature.record_dispatch(ticket, owner);
        let generation = feature.action_revision();
        feature.selection_changed();
        assert_eq!(feature.view().unwrap().camera_ids, ["id"]);
        assert!(!feature.busy());
        assert!(!feature.finish(ticket, owner));
        assert_ne!(feature.action_revision(), generation);
        let next = origin(2);
        feature.observe(
            view(Some((Uuid::new_v4(), next)), false, "preview"),
            Some(next),
        );
        feature.selection_changed();
        assert!(feature.view().is_none());
        feature.observe(view(None, false, "inventory"), Some(next));
        feature.interrupted();
        assert!(feature.view().is_none());
    }

    #[test]
    fn transport_busy_and_local_pending_have_independent_lifetimes() {
        let mut feature = CaptureFeature::default();
        let owner = origin(1);
        feature.observe(view(None, true, "busy"), Some(owner));
        assert!(feature.busy());
        let ticket = Uuid::new_v4();
        feature.record_dispatch(ticket, owner);
        assert!(feature.finish(ticket, owner));
        assert!(feature.busy());
        let revision = feature.action_revision();
        feature.observe(view(None, false, "done"), Some(owner));
        assert!(!feature.busy());
        assert_ne!(feature.action_revision(), revision);
    }
}
