//! Per-member state over kind 478 (mdk#3892): a title one member sets reaches
//! the others' chat lists without touching the timeline, and a write counts
//! only under its authenticated sender.

use sha2::{Digest, Sha256};

use super::push_token_reshare::Fixture;
use super::*;

const TITLE: &str = MEMBER_STATE_SESSION_TITLE_KEY;

fn set(value: Option<&str>) -> AppMessageIntent {
    AppMessageIntent::MemberState {
        value: value.map(str::to_owned),
        updated_at: None,
    }
}

fn row(app: &MarmotApp, label: &str, group_hex: &str) -> ChatListRow {
    app.chat_list_row(label, group_hex).unwrap().unwrap()
}

fn kind_478_events(connection: &rusqlite::Connection) -> i64 {
    connection
        .query_row(
            "SELECT COUNT(*) FROM app_events WHERE kind = ?1",
            [MARMOT_APP_EVENT_KIND_MEMBER_STATE as i64],
            |r| r.get(0),
        )
        .unwrap()
}

fn received(sender: &str, group: &GroupId, plaintext: String) -> ReceivedMessage {
    ReceivedMessage {
        authority: None,
        message_id_hex: hex::encode(Sha256::digest(plaintext.as_bytes())),
        source_message_id_hex: hex::encode(Sha256::digest(plaintext.as_bytes())),
        sender: sender.to_owned(),
        sender_display_name: None,
        group_id: group.clone(),
        source_epoch: 1,
        retention: None,
        plaintext,
        kind: MARMOT_APP_EVENT_KIND_MEMBER_STATE,
        tags: Vec::new(),
        recorded_at: 1,
        received_at: 1,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_title_set_on_one_client_reaches_the_others_chat_list_and_falls_back_after_clear() {
    let mut fx = Fixture::new().await;
    let relay = fx.relay.clone();
    let group = fx.group.clone();
    let hex = fx.group_hex();
    let before = row(&fx.bob.client.app, "bob", &hex);
    assert!(before.session_title.is_none());

    fx.alice
        .client
        .send_app_event(&group, set(Some("Fix login redirect")))
        .await
        .unwrap();
    fx.bob.receive(&relay).await;

    let after = row(&fx.bob.client.app, "bob", &hex);
    let title = after.session_title.clone().expect("title on bob's list");
    assert_eq!(title.title, "Fix login redirect");
    assert_eq!(title.member_id_hex, fx.alice.account_id_hex);
    // The kind stays out of the timeline: nothing else about the row moves.
    assert_eq!(after.title, before.title);
    assert_eq!(after.group_name, before.group_name);
    assert_eq!(after.unread_count, before.unread_count);
    assert_eq!(after.last_message, before.last_message);
    assert_eq!(after.activity_sort_at, before.activity_sort_at);
    assert_eq!(kind_478_events(&fx.bob.raw_connection()), 0);
    // The sender sees its own title too, and the conversation presentation
    // carries it.
    assert_eq!(
        row(&fx.alice.client.app, "alice", &hex)
            .session_title
            .map(|t| t.title),
        Some("Fix login redirect".to_owned())
    );
    let storage = fx
        .bob
        .client
        .app
        .account_storage("bob")
        .unwrap()
        .app_storage();
    assert_eq!(
        storage.session_title(&hex).unwrap().map(|t| t.title),
        Some("Fix login redirect".to_owned())
    );

    fx.alice
        .client
        .send_app_event(&group, set(None))
        .await
        .unwrap();
    fx.bob.receive(&relay).await;
    assert!(row(&fx.bob.client.app, "bob", &hex).session_title.is_none());
    assert!(
        row(&fx.alice.client.app, "alice", &hex)
            .session_title
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_counts_only_under_its_authenticated_sender() {
    let mut fx = Fixture::new().await;
    let group = fx.group.clone();
    let hex = fx.group_hex();
    let alice = fx.alice.account_id_hex.clone();
    let bob = fx.bob.account_id_hex.clone();
    let write = |value: &str| {
        format!(
            r#"{{"v":1,"key":"{TITLE}","value":"{value}","updated_at":{}}}"#,
            unix_now_seconds()
        )
    };
    let slot = |client: &AppClient, member: &str| {
        client
            .app
            .account_storage("alice")
            .unwrap()
            .app_storage()
            .member_state(&hex, member, TITLE)
            .unwrap()
            .and_then(|entry| entry.value)
    };

    // Content naming another member is refused outright.
    let spoof = format!(
        r#"{{"v":1,"key":"{TITLE}","value":"spoof","updated_at":{},"member":"{alice}"}}"#,
        unix_now_seconds()
    );
    fx.alice
        .client
        .apply_received_member_state(&received(&bob, &group, spoof))
        .unwrap();
    assert_eq!(slot(&fx.alice.client, &alice), None);
    assert_eq!(slot(&fx.alice.client, &bob), None);

    // A valid write lands in the sender's own slot and nowhere else.
    fx.alice
        .client
        .apply_received_member_state(&received(&bob, &group, write("Bob's")))
        .unwrap();
    assert_eq!(slot(&fx.alice.client, &bob).as_deref(), Some("Bob's"));
    assert_eq!(slot(&fx.alice.client, &alice), None);

    // A sender outside the group writes nothing.
    let carol = fx.carol.account_id_hex.clone();
    fx.alice
        .client
        .apply_received_member_state(&received(&carol, &group, write("Carol's")))
        .unwrap();
    assert_eq!(slot(&fx.alice.client, &carol), None);
    assert_eq!(kind_478_events(&fx.alice.raw_connection()), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slot_at_the_largest_stamp_refuses_the_next_write_before_sending() {
    let mut fx = Fixture::new().await;
    let group = fx.group.clone();
    let hex = fx.group_hex();
    let alice = fx.alice.account_id_hex.clone();
    let pinned = format!(
        r#"{{"v":1,"key":"{TITLE}","value":"pinned","updated_at":{}}}"#,
        i64::MAX
    );
    fx.alice
        .client
        .apply_received_member_state(&received(&alice, &group, pinned))
        .unwrap();

    let refused = fx
        .alice
        .client
        .send_app_event(&group, set(Some("next")))
        .await;
    assert!(refused.is_err());
    assert_eq!(
        row(&fx.alice.client.app, "alice", &hex)
            .session_title
            .map(|t| t.title),
        Some("pinned".to_owned())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeated_write_still_publishes_the_row() {
    // A retry after the row publish failed finds the slot already applied.
    let mut fx = Fixture::new().await;
    let group = fx.group.clone();
    let hex = fx.group_hex();
    let bob = fx.bob.account_id_hex.clone();
    let write = format!(
        r#"{{"v":1,"key":"{TITLE}","value":"Bob's","updated_at":{}}}"#,
        unix_now_seconds()
    );
    for _ in 0..2 {
        fx.alice.client.take_pending_projection_updates();
        fx.alice
            .client
            .apply_received_member_state(&received(&bob, &group, write.clone()))
            .unwrap();
        let updates = fx.alice.client.take_pending_projection_updates();
        let published = updates
            .iter()
            .find(|update| update.group_id_hex == hex)
            .and_then(|update| update.chat_list_row.as_ref())
            .and_then(|row| row.session_title.as_ref())
            .map(|title| title.title.clone());
        assert_eq!(published.as_deref(), Some("Bob's"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_open_sweep_drops_slots_of_non_members_and_unstored_groups() {
    // Departures are announced in memory only; a crash can leave a departed
    // member's title behind.
    let mut fx = Fixture::new().await;
    let hex = fx.group_hex();
    let bob = fx.bob.account_id_hex.clone();
    let carol = fx.carol.account_id_hex.clone();
    let storage = fx
        .alice
        .client
        .app
        .account_storage("alice")
        .unwrap()
        .app_storage();
    let now = unix_now_seconds();
    storage
        .apply_member_state(&hex, &bob, TITLE, &"b1".repeat(32), Some("Bob's"), now)
        .unwrap();
    storage
        .apply_member_state(&hex, &carol, TITLE, &"c1".repeat(32), Some("Carol's"), now)
        .unwrap();
    let unstored = "ee".repeat(32);
    storage
        .apply_member_state(&unstored, &bob, TITLE, &"d1".repeat(32), Some("stray"), now)
        .unwrap();
    assert_eq!(
        row(&fx.alice.client.app, "alice", &hex)
            .session_title
            .map(|t| t.title),
        Some("Carol's".to_owned())
    );

    fx.alice.client.take_pending_projection_updates();
    fx.alice.client.sweep_member_state_rosters();

    assert!(storage.member_state(&hex, &carol, TITLE).unwrap().is_none());
    assert!(
        storage
            .member_state(&unstored, &bob, TITLE)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        row(&fx.alice.client.app, "alice", &hex)
            .session_title
            .map(|t| t.title),
        Some("Bob's".to_owned())
    );
    assert!(
        fx.alice
            .client
            .take_pending_projection_updates()
            .iter()
            .any(|update| update.group_id_hex == hex)
    );
}

fn title_of(app: &MarmotApp, label: &str, hex: &str) -> Option<String> {
    row(app, label, hex).session_title.map(|t| t.title)
}

fn write_at(value: &str, updated_at: u64) -> String {
    format!(r#"{{"v":1,"key":"{TITLE}","value":"{value}","updated_at":{updated_at}}}"#)
}

fn invalidation(group: &GroupId, plaintext: &str) -> cgka_traits::engine::GroupEvent {
    cgka_traits::engine::GroupEvent::AppMessageInvalidated {
        group_id: group.clone(),
        message_id: cgka_traits::MessageId::new(Sha256::digest(plaintext.as_bytes()).to_vec()),
        epoch: cgka_traits::EpochId(1),
        reason: cgka_traits::engine::AppMessageInvalidationReason::LosingBranch,
        decrypted_payload_ref: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_from_a_losing_branch_is_withdrawn_and_the_earlier_title_returns() {
    let mut fx = Fixture::new().await;
    let group = fx.group.clone();
    let hex = fx.group_hex();
    let bob = fx.bob.account_id_hex.clone();
    let now = unix_now_seconds();
    let kept = write_at("Kept", now);
    let lost = write_at("Lost", now + 10);
    for text in [&kept, &lost] {
        fx.alice
            .client
            .apply_received_member_state(&received(&bob, &group, text.clone()))
            .unwrap();
    }
    assert_eq!(
        title_of(&fx.alice.client.app, "alice", &hex).as_deref(),
        Some("Lost")
    );

    fx.alice.client.take_pending_projection_updates();
    let mut summary = SyncSummary::default();
    fx.alice
        .client
        .observe_event_projection_effects(&invalidation(&group, &lost), &mut summary)
        .unwrap();

    assert_eq!(
        title_of(&fx.alice.client.app, "alice", &hex).as_deref(),
        Some("Kept")
    );
    assert!(
        fx.alice
            .client
            .take_pending_projection_updates()
            .iter()
            .any(|update| update.group_id_hex == hex
                && update
                    .chat_list_row
                    .as_ref()
                    .and_then(|row| row.session_title.as_ref())
                    .is_some_and(|title| title.title == "Kept"))
    );

    // Withdrawing the only write leaves no title, and a repeat is harmless.
    fx.alice
        .client
        .observe_event_projection_effects(&invalidation(&group, &kept), &mut summary)
        .unwrap();
    fx.alice
        .client
        .observe_event_projection_effects(&invalidation(&group, &kept), &mut summary)
        .unwrap();
    assert_eq!(title_of(&fx.alice.client.app, "alice", &hex), None);
}

fn held_send(fx: &Fixture, value: &str) -> (cgka_traits::app_event::MarmotAppEvent, String) {
    let event = cgka_traits::app_event::MarmotAppEvent::new(
        fx.alice.account_id_hex.clone(),
        unix_now_seconds(),
        MARMOT_APP_EVENT_KIND_MEMBER_STATE,
        Vec::new(),
        write_at(value, unix_now_seconds() + 5),
    );
    (event, fx.alice.account_id_hex.clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_write_applies_only_once_a_later_drain_publishes_it() {
    let mut fx = Fixture::new().await;
    let group = fx.group.clone();
    let hex = fx.group_hex();
    let (event, alice) = held_send(&fx, "Queued");
    fx.alice
        .client
        .hold_sent_member_state(&group, &alice, &event)
        .unwrap();
    // Held, not applied: a send that is queued has not been accepted yet.
    assert_eq!(title_of(&fx.alice.client.app, "alice", &hex), None);

    let effects = marmot_session::AccountDeviceEffects {
        published_app_messages: vec![marmot_session::PublishedApplicationMessage {
            publication_observation: None,
            authority: None,
            group_id: group.clone(),
            app_event_id: event.id.clone(),
            message_id: cgka_traits::MessageId::new(vec![0xab; 32]),
            source_epoch: cgka_traits::EpochId(1),
            retention: AppMessageRetentionDecision::new(10, 0),
        }],
        ..Default::default()
    };
    fx.alice
        .client
        .observe_drained_session_events(&effects)
        .await
        .unwrap();
    assert_eq!(
        title_of(&fx.alice.client.app, "alice", &hex).as_deref(),
        Some("Queued")
    );

    // Replaying the accepted result changes nothing.
    fx.alice
        .client
        .observe_drained_session_events(&effects)
        .await
        .unwrap();
    assert_eq!(
        title_of(&fx.alice.client.app, "alice", &hex).as_deref(),
        Some("Queued")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_write_the_drain_refuses_never_applies() {
    let mut fx = Fixture::new().await;
    let group = fx.group.clone();
    let hex = fx.group_hex();
    let (event, alice) = held_send(&fx, "Refused");
    fx.alice
        .client
        .hold_sent_member_state(&group, &alice, &event)
        .unwrap();

    let failed_message_id = cgka_traits::MessageId::new(vec![0xee; 32]);
    let effects = marmot_session::AccountDeviceEffects {
        failures: vec![marmot_session::PublishFailure {
            oversized: None,
            no_usable_relay: false,
            message_id: failed_message_id.clone(),
            reason: "refused".to_owned(),
        }],
        failed_app_messages: vec![marmot_session::FailedApplicationMessage {
            group_id: group.clone(),
            app_event_id: event.id.clone(),
            message_id: failed_message_id,
            reason: "refused".to_owned(),
        }],
        ..Default::default()
    };
    // The drain reports the refused send after dropping the held write.
    assert!(
        fx.alice
            .client
            .observe_drained_session_events(&effects)
            .await
            .is_err()
    );
    assert_eq!(title_of(&fx.alice.client.app, "alice", &hex), None);

    // A published result for the refused id finds nothing held.
    let published = marmot_session::AccountDeviceEffects {
        published_app_messages: vec![marmot_session::PublishedApplicationMessage {
            publication_observation: None,
            authority: None,
            group_id: group.clone(),
            app_event_id: event.id.clone(),
            message_id: cgka_traits::MessageId::new(vec![0xac; 32]),
            source_epoch: cgka_traits::EpochId(1),
            retention: AppMessageRetentionDecision::new(10, 0),
        }],
        ..Default::default()
    };
    fx.alice
        .client
        .observe_drained_session_events(&published)
        .await
        .unwrap();
    assert_eq!(title_of(&fx.alice.client.app, "alice", &hex), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_session_title_key_is_stored_and_a_nul_value_is_refused() {
    let mut fx = Fixture::new().await;
    let group = fx.group.clone();
    let hex = fx.group_hex();
    let bob = fx.bob.account_id_hex.clone();
    let now = unix_now_seconds();
    let other = format!(r#"{{"v":1,"key":"mood","value":"happy","updated_at":{now}}}"#);
    let nul = format!(r#"{{"v":1,"key":"{TITLE}","value":"a\u0000b","updated_at":{now}}}"#);
    for text in [other, nul] {
        fx.alice
            .client
            .apply_received_member_state(&received(&bob, &group, text))
            .unwrap();
    }
    assert_eq!(title_of(&fx.alice.client.app, "alice", &hex), None);
    let refused = fx
        .alice
        .client
        .send_app_event(&group, set(Some("a\0b")))
        .await;
    assert!(refused.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_that_errors_after_the_message_went_out_still_applies_its_own_title() {
    let mut fx = Fixture::new().await;
    let group = fx.group.clone();
    let hex = fx.group_hex();
    fx.alice.client.fail_next_send_after_accept = true;
    assert!(
        fx.alice
            .client
            .send_app_event(&group, set(Some("Sent anyway")))
            .await
            .is_err()
    );
    // The write is still held, not applied and not dropped.
    assert_eq!(title_of(&fx.alice.client.app, "alice", &hex), None);
    let held: String = fx
        .alice
        .raw_connection()
        .query_row(
            "SELECT app_event_id FROM group_member_state_pending WHERE group_id_hex = ?1",
            [&hex],
            |r| r.get(0),
        )
        .expect("the write stays held after a post-accept error");

    // The later durable publication result for that send applies it.
    let effects = marmot_session::AccountDeviceEffects {
        published_app_messages: vec![marmot_session::PublishedApplicationMessage {
            publication_observation: None,
            authority: None,
            group_id: group.clone(),
            app_event_id: held,
            message_id: cgka_traits::MessageId::new(vec![0xad; 32]),
            source_epoch: cgka_traits::EpochId(1),
            retention: AppMessageRetentionDecision::new(10, 0),
        }],
        ..Default::default()
    };
    fx.alice
        .client
        .observe_drained_session_events(&effects)
        .await
        .unwrap();
    assert_eq!(
        title_of(&fx.alice.client.app, "alice", &hex).as_deref(),
        Some("Sent anyway")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_title_survives_a_reinit_and_a_successor_write_replaces_it() {
    let mut fx = Fixture::new().await;
    let group = fx.group.clone();
    let hex = fx.group_hex();
    fx.alice
        .client
        .send_app_event(&group, set(Some("Before reinit")))
        .await
        .unwrap();
    assert_eq!(
        title_of(&fx.alice.client.app, "alice", &hex).as_deref(),
        Some("Before reinit")
    );

    let successor = fx
        .alice
        .client
        .create_group("Upgraded", &[])
        .await
        .unwrap()
        .operation
        .expect("successor group");
    let successor_hex = hex::encode(successor.as_slice());
    super::reinit_continuity::record_and_stitch_reinit(
        &mut fx.alice.client,
        &group,
        &successor,
        0x0020,
    );

    // The chat list now shows the successor, which has no write of its own.
    assert_eq!(
        title_of(&fx.alice.client.app, "alice", &successor_hex).as_deref(),
        Some("Before reinit")
    );
    assert_eq!(
        title_of(&fx.alice.client.app, "alice", &hex).as_deref(),
        Some("Before reinit")
    );

    fx.alice
        .client
        .send_app_event(&successor, set(Some("After reinit")))
        .await
        .unwrap();
    assert_eq!(
        title_of(&fx.alice.client.app, "alice", &successor_hex).as_deref(),
        Some("After reinit")
    );
}
