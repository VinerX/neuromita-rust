//! Execute the exact production chat receipt model against the actual desktop contracts.
#![cfg(feature = "rune-ui")]
#![allow(dead_code, unused_imports)]
#[path = "../src/bin/desktop-common"]
mod desktop_common {
    pub mod contracts;
}
#[path = "../src/bin/neuromita-rune/features/chat"]
mod desktop {
    #[path = "operations.rs"]
    mod operations;
    use crate::desktop_common::contracts::ChatOrigin;
    use neuromita::character::CharacterId;
    use operations::{ChatOperations, SubmissionKind, SubmissionReceiptKind};
    use uuid::Uuid;

    #[test]
    fn file_receipt_returns_the_admitted_instance_not_a_path_lookup() {
        let origin = ChatOrigin {
            character: CharacterId::Crazy,
            selection_revision: 7,
        };
        let mut operations = ChatOperations::default();
        let first = Uuid::new_v4();
        let file = Uuid::new_v4();
        let newer = Uuid::new_v4();
        operations.record_submission(
            first,
            origin,
            "draft".into(),
            SubmissionKind::File {
                id: file,
                path: "same.txt".into(),
            },
            12,
        );
        assert!(
            operations
                .finish_submission(
                    first,
                    ChatOrigin {
                        selection_revision: 8,
                        ..origin
                    },
                    SubmissionReceiptKind::Chat,
                    Ok(())
                )
                .is_none()
        );
        assert!(
            operations
                .finish_submission(first, origin, SubmissionReceiptKind::Capture, Ok(()))
                .is_none()
        );
        let sent = operations
            .finish_submission(first, origin, SubmissionReceiptKind::Chat, Ok(()))
            .unwrap()
            .unwrap();
        assert_eq!(
            sent.kind,
            SubmissionKind::File {
                id: file,
                path: "same.txt".into()
            }
        );
        assert_eq!(sent.draft_generation, 12);
        let second = Uuid::new_v4();
        operations.record_submission(
            second,
            origin,
            "draft".into(),
            SubmissionKind::File {
                id: newer,
                path: "same.txt".into(),
            },
            13,
        );
        assert!(
            operations
                .finish_submission(first, origin, SubmissionReceiptKind::Chat, Ok(()))
                .is_none()
        );
        assert!(operations.message_pending());
        let sent = operations
            .finish_submission(second, origin, SubmissionReceiptKind::Chat, Ok(()))
            .unwrap()
            .unwrap();
        assert_eq!(
            sent.kind,
            SubmissionKind::File {
                id: newer,
                path: "same.txt".into()
            }
        );
        assert_eq!(sent.draft_generation, 13);
        assert!(!operations.message_pending());
    }
}
