//! Applying per-member state (kind 478) on the account worker; see
//! `crate::member_state` for the wire and rules.
use cgka_traits::GroupId;

use super::AppClient;
use crate::member_state::{MemberStateWrite, decode};
use crate::{AppError, AppProjectionUpdate, ChatListUpdateTrigger};

const TRACE_TARGET: &str = "marmot_app::member_state";

impl AppClient {
    /// Hold the write this device is about to send. Its slot changes only
    /// when the publication settles; see [`Self::settle_published_member_state`].
    pub(crate) fn hold_sent_member_state(
        &mut self,
        group_id: &GroupId,
        sender: &str,
        event: &cgka_traits::app_event::MarmotAppEvent,
    ) -> Result<(), AppError> {
        let write = decode(&event.content)?;
        self.app.queue_member_state_write(
            &self.state.label,
            &hex::encode(group_id.as_slice()),
            &event.id,
            sender,
            &write,
        )
    }

    /// Forget a held write whose send failed. A held write left behind would
    /// only be dropped by the cap, so a failure to drop it is logged.
    pub(crate) fn discard_held_member_state(&mut self, group_id: &GroupId, app_event_id: &str) {
        if let Err(error) = self.app.discard_member_state_write(
            &self.state.label,
            &hex::encode(group_id.as_slice()),
            app_event_id,
        ) {
            tracing::warn!(
                target: TRACE_TARGET,
                method = "discard_held_member_state",
                error_kind = error.privacy_safe_kind(),
                "could not drop a refused member state write",
            );
        }
    }

    /// Withdraw the write a losing branch delivered, and restore the sender's
    /// best surviving write.
    pub(crate) fn retract_member_state_source(
        &mut self,
        group_id: &GroupId,
        source_message_id: &cgka_traits::MessageId,
    ) -> Result<(), AppError> {
        let group_id_hex = hex::encode(group_id.as_slice());
        if self.app.retract_member_state_source(
            &self.state.label,
            &group_id_hex,
            &hex::encode(source_message_id.as_slice()),
        )? {
            self.publish_member_state_chat_list_row(group_id_hex)?;
        }
        Ok(())
    }

    /// Apply a received write. The slot owner is the authenticated MLS sender,
    /// and only a current member's write counts. Malformed content and a
    /// non-member sender are dropped; they never reach the timeline. A storage
    /// or membership-read failure is returned, as for any other received
    /// message, so the write is not silently lost.
    pub(crate) fn apply_received_member_state(
        &mut self,
        message: &crate::ReceivedMessage,
    ) -> Result<(), AppError> {
        let write = match decode(&message.plaintext) {
            Ok(write) => write,
            Err(error) => {
                tracing::warn!(
                    target: TRACE_TARGET,
                    method = "apply_received_member_state",
                    error_kind = error.privacy_safe_kind(),
                    "ignoring a malformed member state write",
                );
                return Ok(());
            }
        };
        let is_member = self
            .runtime
            .canonical_group_membership(&message.group_id)
            .map_err(AppError::from)?
            .member_leaves
            .iter()
            .any(|leaf| hex::encode(leaf.member.as_slice()) == message.sender);
        if !is_member {
            tracing::warn!(
                target: TRACE_TARGET,
                method = "apply_received_member_state",
                "ignoring a member state write from a non-member",
            );
            return Ok(());
        }
        self.apply_member_state(
            &message.group_id,
            &message.sender,
            &message.source_message_id_hex,
            &write,
        )
    }

    fn apply_member_state(
        &mut self,
        group_id: &GroupId,
        member_id_hex: &str,
        source_message_id_hex: &str,
        write: &MemberStateWrite,
    ) -> Result<(), AppError> {
        let group_id_hex = hex::encode(group_id.as_slice());
        self.app.apply_member_state_message(
            &self.state.label,
            &group_id_hex,
            member_id_hex,
            source_message_id_hex,
            write,
        )?;
        // Published even when the write was superseded: a retry after this
        // publish failed finds the slot already applied, and still owes the
        // host the row.
        self.publish_member_state_chat_list_row(group_id_hex)
    }

    /// Departures are announced in memory only, so a crash after a member
    /// left can keep its slots. Once per open, with group state readable, drop
    /// the slots of anyone no longer a member and of groups never stored.
    /// Best-effort: a group whose membership cannot be read keeps its slots.
    pub(crate) fn sweep_member_state_rosters(&mut self) {
        if let Err(error) = self.try_sweep_member_state_rosters() {
            tracing::warn!(
                target: TRACE_TARGET,
                method = "sweep_member_state_rosters",
                error_kind = error.privacy_safe_kind(),
                "member state roster sweep failed; retried on the next open",
            );
        }
    }

    fn try_sweep_member_state_rosters(&mut self) -> Result<(), AppError> {
        let storage = self.app.account_storage(&self.state.label)?;
        let storage = storage.app_storage();
        storage.delete_member_state_for_unstored_groups()?;
        let mut writers_by_group = std::collections::BTreeMap::<String, Vec<String>>::new();
        // A ReInit successor still shows its predecessors' titles, so their
        // writers are checked against the current head's roster.
        for (group_id_hex, member_id_hex) in storage.member_state_writers()? {
            writers_by_group
                .entry(storage.resolve_reinit_lineage_head_hex(&group_id_hex)?)
                .or_default()
                .push(member_id_hex);
        }
        for (group_id_hex, writers) in writers_by_group {
            let Ok(bytes) = hex::decode(&group_id_hex) else {
                continue;
            };
            let Ok(membership) = self
                .runtime
                .canonical_group_membership(&GroupId::new(bytes))
            else {
                continue;
            };
            let departed = writers
                .into_iter()
                .filter(|writer| {
                    !membership
                        .member_leaves
                        .iter()
                        .any(|leaf| hex::encode(leaf.member.as_slice()) == *writer)
                })
                .collect::<Vec<_>>();
            if storage.delete_member_state_for_members(&group_id_hex, &departed)? > 0 {
                self.publish_member_state_chat_list_row(group_id_hex)?;
            }
        }
        Ok(())
    }

    /// Drop the slots of members that left, and republish the chat list row
    /// when that changes its title.
    pub(super) fn remove_departed_member_state(
        &mut self,
        group_id: &GroupId,
        departed_members: &[crate::MemberId],
    ) -> Result<(), AppError> {
        let group_id_hex = hex::encode(group_id.as_slice());
        if self.app.remove_member_state_for_departed(
            &self.state.label,
            &group_id_hex,
            departed_members,
        )? {
            self.publish_member_state_chat_list_row(group_id_hex)?;
        }
        Ok(())
    }

    pub(super) fn publish_member_state_chat_list_row(
        &mut self,
        group_id_hex: String,
    ) -> Result<(), AppError> {
        let chat_list_row = self.app.chat_list_row(&self.state.label, &group_id_hex)?;
        self.pending_projection_updates.push(AppProjectionUpdate {
            group_id_hex,
            timeline_messages: Vec::new(),
            timeline_changes: Vec::new(),
            chat_list_row,
            chat_list_trigger: ChatListUpdateTrigger::SnapshotRefresh,
        });
        Ok(())
    }
}
