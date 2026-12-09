### Added

- Migration 0253 adds `group_member_state`, one row per `(group_id_hex, member_id_hex, key)` holding `value` (NULL is a
  clear), the writer's `updated_at` and a local `changed_at` ordinal. It has no foreign key to `account_groups`, because
  a write can arrive in the same batch as the Welcome that adds the device, before the group row exists; a trigger
  deletes a group's rows when its `account_groups` row is deleted. An index on `(group_id_hex, key, changed_at
  DESC, member_id_hex)` serves both the next ordinal and a chat's most recently applied non-null value. `apply_member_state` keeps
  the write with the newest `updated_at` and breaks equal times by value bytes with a value beating a clear; each
  applied write takes the next `changed_at` for its group and key, so ranking members' titles never reads a clock.
  `member_state`, `next_member_state_updated_at`, `member_state_writers`, `delete_member_state_for_members`,
  `delete_member_state_for_unstored_groups` and `session_title` read and prune slots; reads use the WAL read
  connection. `ChatListRow` and `ConversationPresentation` carry `session_title: Option<ChatSessionTitle>`, derived at
  read time from the most recently applied non-null `session_title` of an unblocked member, falling back along the
  `app_group_reinit_continuity` edges to the nearest predecessor with one when a ReInit successor has none.
