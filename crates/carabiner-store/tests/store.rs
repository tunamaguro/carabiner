use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use carabiner_activitypub::{ReceivedActivity, RemoteActor, Signer};
use carabiner_domain::port::{Federation, Mailer};
use carabiner_domain::{
    Account, AccountId, Attachment, Boost, Effects, Emoji, Event, Follow, FollowState, Host,
    Invite, Mail, MailContent, NotificationId, NotificationKind, Post, PostId, Reaction,
    Restriction, RestrictionKind, RestrictionTarget, RichText, Role, Session, Span, SpanKind,
    StoredMedia, Token, Visibility, WebUrl,
};
use carabiner_job_queue::Worker;
use carabiner_store::{PgStore, SqliteStore};

trait TestStore: carabiner_domain::port::Store + carabiner_activitypub::FederationStore {
    fn event_worker(&self, federation: Arc<dyn Federation>) -> Worker<Arc<dyn Federation>>;
    fn mail_worker(&self, mailer: Arc<dyn Mailer>) -> Worker<Arc<dyn Mailer>>;
}

impl TestStore for SqliteStore {
    fn event_worker(&self, federation: Arc<dyn Federation>) -> Worker<Arc<dyn Federation>> {
        self.event_worker(federation)
    }

    fn mail_worker(&self, mailer: Arc<dyn Mailer>) -> Worker<Arc<dyn Mailer>> {
        self.mail_worker(mailer)
    }
}

impl TestStore for PgStore {
    fn event_worker(&self, federation: Arc<dyn Federation>) -> Worker<Arc<dyn Federation>> {
        self.event_worker(federation)
    }

    fn mail_worker(&self, mailer: Arc<dyn Mailer>) -> Worker<Arc<dyn Mailer>> {
        self.mail_worker(mailer)
    }
}

macro_rules! test_both_stores {
    ($($name:ident,)*) => {
        mod sqlite {
            $(
                #[tokio::test]
                async fn $name() {
                    let conn = rusqlite::Connection::open_in_memory().expect("cannot open SQLite");
                    let conn = carabiner_rusqlite::AsyncConnection::new(conn);
                    let store = super::SqliteStore::new(conn);
                    store.migrate().await.expect("cannot migrate");
                    super::$name(&store).await;
                }
            )*
        }

        mod postgres {
            $(
                #[test_context::test_context(carabiner_test_db::PostgresDatabase)]
                #[tokio::test]
                async fn $name(db: &carabiner_test_db::PostgresDatabase) {
                    let store = super::PgStore::new((**db).clone());
                    store.migrate().await.expect("cannot migrate");
                    super::$name(&store).await;
                }
            )*
        }
    };
}

test_both_stores! {
    local_username_can_be_taken_only_once,
    confirmed_application_registers_one_user,
    failed_login_is_counted_once,
    mail_is_handed_over_as_saved,
    edit_replaces_only_what_an_edit_can_change,
    local_timeline_contains_public_posts_of_this_instance,
    bookmarks_are_listed_in_the_order_they_were_added,
    follows_are_listed_by_state_and_direction,
    upload_beyond_the_total_is_not_saved,
    handle_finds_newest_account_ignoring_case,
    invite_registers_one_user,
    login_ends_when_password_changes_or_user_is_suspended_or_deleted,
    expired_logins_and_invites_are_deleted,
    profile_change_leaves_other_columns,
    account_view_counts_and_relates_to_viewer,
    local_users_are_listed_by_username,
    deleted_account_is_not_found_and_adds_nothing,
    purge_removes_everything_of_an_account,
    every_event_is_announced_as_saved,
    effects_are_saved_only_with_a_change,
    only_local_users_are_notified_of_others,
    notification_disappears_with_its_cause,
    post_is_returned_as_saved_with_its_counts,
    only_posts_related_to_this_instance_are_relevant,
    deleted_received_post_cannot_be_saved_later,
    involved_accounts_are_returned_once,
    thread_contains_ancestors_and_replies_once,
    home_timeline_pages_through_posts_and_boosts,
    lists_contain_only_posts_visible_to_viewer,
    hidden_accounts_are_left_out_of_lists,
    host_restrictions_reach_the_hosts_they_cover,
    unused_media_are_listed_and_found_only_by_the_owner,
    settings_are_default_until_saved,
    actor_keeps_its_id_when_saved_again,
    post_id_belongs_to_one_uri,
    inboxes_are_returned_once,
    signing_key_and_follow_uri_are_kept,
    cancelled_activity_is_accepted_again_only_if_it_is_a_follow,
    repeated_reaction_and_boost_last_until_all_are_cancelled,
}

const NOTHING: Effects = Effects {
    events: Vec::new(),
    notifications: Vec::new(),
    mails: Vec::new(),
};

fn alice() -> AccountId {
    AccountId::from_i64(1)
}

fn bob() -> AccountId {
    AccountId::from_i64(2)
}

fn carol() -> AccountId {
    AccountId::from_i64(3)
}

fn dave() -> AccountId {
    AccountId::from_i64(4)
}

fn account(id: AccountId, username: &str, host: Option<&str>) -> Account {
    Account {
        id,
        handle: carabiner_domain::Handle {
            username: username.to_owned(),
            host: host.map(|host| carabiner_domain::Host::parse(host).unwrap()),
        },
        display_name: username.to_owned(),
        bio: RichText::default(),
        avatar: None,
        approves_followers: false,
        shown_to_visitors: carabiner_domain::VisitorAccess::PublicOnly,
        suspended: false,
        origin_url: None,
    }
}

fn user(account_id: AccountId, role: Role) -> carabiner_domain::User {
    carabiner_domain::User {
        account_id,
        role,
        password_hash: "hash".to_owned(),
        failed_logins: 0,
        last_login_at: None,
        read_notification: None,
    }
}

async fn insert_local(store: &impl TestStore, id: AccountId, username: &str) -> bool {
    let user = user(id, Role::Member);
    store
        .insert_user(&account(id, username, None), &user)
        .await
        .unwrap()
}

fn actor(uri: &str) -> RemoteActor {
    RemoteActor {
        uri: uri.to_owned(),
        inbox: format!("{uri}/inbox"),
        shared_inbox: None,
        followers: None,
        key_id: format!("{uri}#key"),
        public_key: vec![1],
        fetched_at: UNIX_EPOCH,
    }
}

async fn insert_remote(store: &impl TestStore, id: AccountId, username: &str) {
    let account = account(id, username, Some("remote.example"));
    let actor = actor(&format!("https://remote.example/{username}"));
    store.save_actor(&account, &actor).await.unwrap();
}

fn follow(id: i64, follower: AccountId, followee: AccountId, state: FollowState) -> Follow {
    Follow {
        id: carabiner_domain::FollowId::from_i64(id),
        follower,
        followee,
        state,
    }
}

fn post(id: i64, author: AccountId, in_reply_to: Option<i64>) -> Post {
    Post {
        id: PostId::from_i64(id),
        author,
        warning: None,
        body: RichText::new("hello".to_owned(), Vec::new()),
        visibility: Visibility::Public,
        in_reply_to: in_reply_to.map(PostId::from_i64),
        mentions: Vec::new(),
        attachments: Vec::new(),
        is_partial: false,
        published_at: UNIX_EPOCH,
        edited_at: None,
        origin_url: None,
    }
}

async fn add_post(store: &impl TestStore, post: &Post) {
    assert!(store.insert_post(post, NOTHING).await.unwrap());
}

/// 承認済みのフォローを加える
async fn add_follow(store: &impl TestStore, id: i64, follower: AccountId, followee: AccountId) {
    let follow = follow(id, follower, followee, FollowState::Accepted);
    assert!(store.insert_follow(&follow, NOTHING).await.unwrap());
}

fn reaction(id: i64, account: AccountId, post: i64, emoji: Option<&str>) -> Reaction {
    Reaction {
        id: carabiner_domain::ReactionId::from_i64(id),
        account,
        post: PostId::from_i64(post),
        emoji: emoji.map(|emoji| Emoji::parse(emoji).unwrap()),
    }
}

fn boost(id: i64, account: AccountId, post: i64) -> Boost {
    Boost {
        id: carabiner_domain::BoostId::from_i64(id),
        account,
        post: PostId::from_i64(post),
    }
}

fn bookmark(id: i64, account: AccountId, post: i64) -> carabiner_domain::Bookmark {
    carabiner_domain::Bookmark {
        id: carabiner_domain::BookmarkId::from_i64(id),
        account,
        post: PostId::from_i64(post),
    }
}

fn notify(id: i64, recipient: AccountId, actor: AccountId, kind: NotificationKind) -> Effects {
    Effects {
        notifications: vec![carabiner_domain::Notification {
            id: NotificationId::from_i64(id),
            recipient,
            actor,
            kind,
        }],
        ..NOTHING
    }
}

async fn notification_ids(store: &impl TestStore, recipient: AccountId) -> Vec<i64> {
    let views = store.list_notifications(recipient, None, 100).await;
    let ids = views.unwrap().into_iter().map(|view| view.notification.id);
    ids.map(NotificationId::as_i64).collect()
}

fn positions(entries: &[carabiner_domain::TimelineEntry]) -> Vec<i64> {
    entries.iter().map(|e| e.position.as_i64()).collect()
}

fn token(digit: &str) -> Token {
    Token::parse(&digit.repeat(64)).unwrap()
}

fn invite(token: Token, invited_by: AccountId) -> Invite {
    Invite {
        token,
        invited_by,
        expires_at: UNIX_EPOCH + Duration::from_secs(100),
    }
}

fn session(account_id: AccountId) -> Session {
    Session {
        account_id,
        expires_at: UNIX_EPOCH + Duration::from_secs(100),
    }
}

async fn insert_media(store: &impl TestStore, digit: &str, owner: AccountId) -> StoredMedia {
    let file = StoredMedia {
        key: carabiner_domain::MediaKey::parse(&digit.repeat(32)).unwrap(),
        format: carabiner_domain::MediaFormat::WebP,
    };
    let media = carabiner_domain::Media {
        file: file.clone(),
        owner,
        size: 10,
        uploaded_at: UNIX_EPOCH,
    };
    assert!(store.insert_media(&media, None).await.unwrap());
    let saved = store.find_media(&file.key, Some(owner)).await.unwrap();
    assert_eq!(saved, Some(media));
    file
}

fn host_restriction(host: &Host, kind: RestrictionKind) -> Restriction {
    Restriction {
        target: RestrictionTarget::Host(host.clone()),
        kind,
    }
}

/// 保存した出来事のうち、`announce` に渡ったものを返す
async fn announced(store: &impl TestStore) -> Vec<Event> {
    #[derive(Default)]
    struct Recorder(std::sync::Mutex<Vec<Event>>);

    impl Federation for Recorder {
        fn announce(
            &self,
            event: Event,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<(), carabiner_domain::Failure>> + Send + '_>,
        > {
            self.0.lock().unwrap().push(event);
            Box::pin(async { Ok(()) })
        }
    }

    // 最後に保存した出来事が渡るまで待てば、その前に保存した出来事も渡っている
    let last = Event::PostPublished(PostId::from_i64(i64::MAX));
    store.save_event(last.clone()).await.unwrap();
    let recorder = Arc::new(Recorder::default());
    let last_is_announced = async {
        while !recorder.0.lock().unwrap().contains(&last) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let worker = store.event_worker(recorder.clone());
    tokio::time::timeout(
        Duration::from_secs(20),
        worker.run_with_graceful_shutdown(last_is_announced),
    )
    .await
    .expect("the last event was not announced");

    let mut events = recorder.0.lock().unwrap().clone();
    events.retain(|event| *event != last);
    events
}

async fn local_username_can_be_taken_only_once(store: &impl TestStore) {
    insert_remote(store, bob(), "alice").await;

    assert!(insert_local(store, alice(), "alice").await);
    assert!(!insert_local(store, carol(), "alice").await);

    let found = store
        .find_account_by_handle(&"@alice".parse().unwrap())
        .await
        .unwrap();
    assert_eq!(found, Some(account(alice(), "alice", None)));
}

async fn handle_finds_newest_account_ignoring_case(store: &impl TestStore) {
    let newest = Account {
        display_name: "Bob".to_owned(),
        bio: RichText::new(
            "see https://example.com @alice".to_owned(),
            vec![
                Span {
                    start: 4,
                    end: 23,
                    kind: SpanKind::Link(WebUrl::parse("https://example.com").unwrap()),
                },
                Span {
                    start: 24,
                    end: 30,
                    kind: SpanKind::Mention(alice()),
                },
            ],
        ),
        approves_followers: true,
        origin_url: WebUrl::parse("https://remote.example/@Bob"),
        ..account(dave(), "Bob", Some("remote.example"))
    };
    insert_local(store, alice(), "bob").await;
    insert_remote(store, bob(), "Bob").await;
    store
        .save_actor(&newest, &actor("https://remote.example/new"))
        .await
        .unwrap();
    insert_remote(store, carol(), "bobby").await;

    let found = store
        .find_account_by_handle(&"@bOB@REMOTE.example".parse().unwrap())
        .await
        .unwrap();

    assert_eq!(found, Some(newest));
}

async fn invite_registers_one_user(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    let invite = invite(token("a"), alice());
    store.insert_invite(&invite).await.unwrap();
    let register = async |id: AccountId, username, token: Token| {
        let user = user(id, Role::Admin);
        let account = account(id, username, None);
        let is_registered = store.insert_invited_user(&account, &user, &token).await;
        assert_eq!(
            store.find_user(id).await.unwrap(),
            is_registered.as_ref().unwrap().then_some(user)
        );
        is_registered.unwrap()
    };

    assert!(!register(bob(), "bob", token("b")).await);
    assert!(!register(bob(), "alice", invite.token.clone()).await);
    let unused = store.find_invite(&invite.token).await.unwrap();
    assert_eq!(unused.as_ref(), Some(&invite));
    assert!(register(bob(), "bob", invite.token.clone()).await);
    assert_eq!(store.find_invite(&invite.token).await.unwrap(), None);
    assert!(!register(carol(), "carol", invite.token.clone()).await);
}

async fn confirmed_application_registers_one_user(store: &impl TestStore) {
    let apply = async |id, username: &str, email: &str, digit| {
        let application = carabiner_domain::Application {
            id: carabiner_domain::ApplicationId::from_i64(id),
            username: carabiner_domain::Username::parse(username).unwrap(),
            email: carabiner_domain::EmailAddress::parse(email).unwrap(),
            message: "hello".to_owned(),
            password_hash: "hash".to_owned(),
        };
        let token = token(digit);
        let is_saved = store
            .insert_application(&application, &token, NOTHING)
            .await;
        is_saved.unwrap().then_some(application)
    };
    let register = async |application: &carabiner_domain::Application, id| {
        let account = account(id, application.username.as_str(), None);
        let user = user(id, Role::Member);
        let is_registered = store.insert_applied_user(&account, &user, application.id, NOTHING);
        is_registered.await.unwrap()
    };
    let first = apply(1, "alice", "alice@mail.example", "1").await.unwrap();
    assert_eq!(apply(2, "other", "ALICE@mail.example", "2").await, None);
    let second = apply(2, "bob", "bob@mail.example", "2").await.unwrap();
    apply(3 << 16, "carol", "carol@mail.example", "3")
        .await
        .unwrap();
    assert_eq!(store.list_applications().await.unwrap(), []);

    for application in [&first, &second] {
        store.confirm_application(application.id).await.unwrap();
    }
    let latest = UNIX_EPOCH + Duration::from_millis(3);
    store.delete_unconfirmed_applications(latest).await.unwrap();
    let remains = async |digit| {
        let found = store.find_application_by_token(&token(digit)).await;
        found.unwrap().is_some()
    };
    assert!(remains("3").await);
    let after = latest + Duration::from_millis(1);
    store.delete_unconfirmed_applications(after).await.unwrap();
    assert!(!remains("3").await);

    let found = store.find_application_by_token(&token("1")).await.unwrap();
    assert_eq!(found.as_ref(), Some(&first));
    let listed = store.list_applications().await.unwrap();
    assert_eq!(listed, [first.clone(), second.clone()]);
    assert!(register(&first, alice()).await);
    assert!(!register(&first, carol()).await);
    assert!(store.is_username_used(&first.username).await.unwrap());
    let rejected = store.delete_application(second.id, NOTHING);
    rejected.await.unwrap();
    assert!(!register(&second, bob()).await);
    assert!(!store.is_username_used(&second.username).await.unwrap());
}

async fn failed_login_is_counted_once(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    let now = UNIX_EPOCH + Duration::from_secs(5);
    let count = async |failed_logins| {
        let counted = store.count_failed_login(alice(), failed_logins, now).await;
        counted.unwrap()
    };
    assert!(count(0).await);
    // 同時に受け取った別のパスワードは、数えられた回数を読み直してから確かめる
    assert!(!count(0).await);
    assert!(count(1).await);

    let user = store.find_user(alice()).await.unwrap().unwrap();
    assert_eq!((user.failed_logins, user.last_login_at), (2, Some(now)));
    store.clear_failed_logins(alice()).await.unwrap();
    let user = store.find_user(alice()).await.unwrap().unwrap();
    assert_eq!(user.failed_logins, 0);
}

async fn mail_is_handed_over_as_saved(store: &impl TestStore) {
    #[derive(Default)]
    struct Recorder {
        sent: std::sync::Mutex<Vec<Mail>>,
        added: tokio::sync::Notify,
    }

    impl Mailer for Recorder {
        fn send<'a>(
            &'a self,
            mail: &'a Mail,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<(), carabiner_domain::Failure>> + Send + 'a>,
        > {
            self.sent.lock().unwrap().push(mail.clone());
            self.added.notify_one();
            Box::pin(async { Ok(()) })
        }
    }

    insert_local(store, alice(), "alice").await;
    let username = carabiner_domain::Username::parse("bob").unwrap();
    for content in [
        MailContent::ConfirmAddress(token("a")),
        MailContent::Approved(username.clone()),
        MailContent::Rejected(username),
    ] {
        let mail = Mail {
            to: carabiner_domain::EmailAddress::parse("bob@mail.example").unwrap(),
            content,
        };
        let effects = Effects {
            mails: vec![mail.clone()],
            ..NOTHING
        };
        let profile = account(alice(), "alice", None);
        store.update_profile(&profile, effects).await.unwrap();

        let recorder = Arc::new(Recorder::default());
        let worker = store.mail_worker(recorder.clone());
        let sent = recorder.added.notified();
        tokio::time::timeout(
            Duration::from_secs(20),
            worker.run_with_graceful_shutdown(sent),
        )
        .await
        .expect("the mail was not sent");
        assert_eq!(*recorder.sent.lock().unwrap(), [mail]);
    }
}

async fn login_ends_when_password_changes_or_user_is_suspended_or_deleted(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    let log_in = async |digit, account, hash| {
        let session = session(account);
        let is_inserted = store.insert_session(&token(digit), &session, hash).await;
        let found = store.find_session(&token(digit)).await.unwrap();
        assert_eq!(found, is_inserted.as_ref().unwrap().then_some(session));
        is_inserted.unwrap()
    };
    let is_logged_in = async |digit| store.find_session(&token(digit)).await.unwrap().is_some();
    let has_invite = async |digit| store.find_invite(&token(digit)).await.unwrap().is_some();
    let invite = async |digit| {
        let invite = invite(token(digit), alice());
        store.insert_invite(&invite).await.unwrap();
    };
    assert!(log_in("b", bob(), "hash").await);

    assert!(log_in("1", alice(), "hash").await);
    invite("1").await;
    store.set_password_hash(alice(), "new").await.unwrap();
    assert!(!is_logged_in("1").await);
    assert!(has_invite("1").await);
    assert!(!log_in("1", alice(), "hash").await);

    assert!(log_in("2", alice(), "new").await);
    store.set_suspended(alice(), true).await.unwrap();
    assert!(!is_logged_in("2").await);
    assert!(!has_invite("1").await);
    assert!(!log_in("2", alice(), "new").await);

    store.set_suspended(alice(), false).await.unwrap();
    assert!(log_in("3", alice(), "new").await);
    invite("3").await;
    store.mark_account_deleted(alice(), NOTHING).await.unwrap();
    assert!(!is_logged_in("3").await);
    assert!(!has_invite("3").await);
    assert!(!log_in("3", alice(), "new").await);

    assert!(is_logged_in("b").await);
    store.delete_session(&token("b")).await.unwrap();
    assert!(!is_logged_in("b").await);
}

async fn expired_logins_and_invites_are_deleted(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    for digit in ["1", "2"] {
        let (token, session) = (token(digit), session(alice()));
        let is_inserted = store.insert_session(&token, &session, "hash").await;
        assert!(is_inserted.unwrap());
    }
    let expired = invite(token("1"), alice());
    let extended = expired.expires_at + Duration::from_millis(1);
    let valid = Invite {
        token: token("2"),
        expires_at: extended,
        ..expired.clone()
    };
    store.insert_invite(&expired).await.unwrap();
    store.insert_invite(&valid).await.unwrap();
    store.extend_session(&token("2"), extended).await.unwrap();

    store.delete_expired(expired.expires_at).await.unwrap();

    assert_eq!(store.find_session(&token("1")).await.unwrap(), None);
    assert_eq!(store.find_invite(&token("1")).await.unwrap(), None);
    let session = store.find_session(&token("2")).await.unwrap().unwrap();
    assert_eq!(session.expires_at, extended);
    assert_eq!(store.find_invite(&token("2")).await.unwrap(), Some(valid));
}

async fn profile_change_leaves_other_columns(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    let file = insert_media(store, "a", alice()).await;
    let changed = Account {
        display_name: "Alice".to_owned(),
        bio: RichText::new("bio".to_owned(), Vec::new()),
        avatar: Some(carabiner_domain::Avatar::Stored(file)),
        approves_followers: true,
        shown_to_visitors: carabiner_domain::VisitorAccess::Nothing,
        ..account(alice(), "alice", None)
    };
    let given = Account {
        suspended: true,
        origin_url: WebUrl::parse("https://example.com"),
        ..account(alice(), "renamed", Some("other.example"))
    };

    let given = Account {
        display_name: changed.display_name.clone(),
        bio: changed.bio.clone(),
        avatar: changed.avatar.clone(),
        approves_followers: true,
        shown_to_visitors: changed.shown_to_visitors,
        ..given
    };
    store.update_profile(&given, NOTHING).await.unwrap();

    assert_eq!(store.find_account(alice()).await.unwrap(), Some(changed));
}

async fn account_view_counts_and_relates_to_viewer(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    for (id, username) in [(bob(), "bob"), (carol(), "carol"), (dave(), "dave")] {
        insert_remote(store, id, username).await;
    }
    add_follow(store, 1, alice(), bob()).await;
    add_follow(store, 2, bob(), alice()).await;
    add_follow(store, 3, carol(), bob()).await;
    for follow in [
        follow(4, dave(), bob(), FollowState::Pending),
        follow(5, alice(), carol(), FollowState::Pending),
        follow(6, dave(), alice(), FollowState::Pending),
        follow(7, bob(), dave(), FollowState::Pending),
    ] {
        store.insert_follow(&follow, NOTHING).await.unwrap();
    }
    add_post(store, &post(1, bob(), None)).await;
    for (target, kind) in [
        (bob(), RestrictionKind::Mute),
        (dave(), RestrictionKind::Block),
    ] {
        let restriction = Restriction {
            target: RestrictionTarget::Account(target),
            kind,
        };
        let inserted = store.insert_restriction(alice(), &restriction, NOTHING);
        inserted.await.unwrap();
    }
    let view = async |id, viewer| store.view_account(id, viewer).await.unwrap().unwrap();

    let bob_view = view(bob(), Some(alice())).await;
    assert_eq!(bob_view.account.id, bob());
    assert_eq!(
        (bob_view.posts, bob_view.followers, bob_view.following),
        (1, 2, 1)
    );
    let nothing = carabiner_domain::Relationship::default();
    for (id, viewer, expected) in [
        (
            bob(),
            Some(alice()),
            carabiner_domain::Relationship {
                following: Some(FollowState::Accepted),
                followed_by: true,
                muting: true,
                ..nothing
            },
        ),
        (
            carol(),
            Some(alice()),
            carabiner_domain::Relationship {
                following: Some(FollowState::Pending),
                ..nothing
            },
        ),
        (
            dave(),
            Some(alice()),
            carabiner_domain::Relationship {
                blocking: true,
                ..nothing
            },
        ),
        (bob(), None, nothing),
    ] {
        assert_eq!(view(id, viewer).await.relationship, expected, "{id:?}");
    }
}

async fn local_users_are_listed_by_username(store: &impl TestStore) {
    insert_local(store, alice(), "zoe").await;
    insert_local(store, bob(), "bob").await;
    insert_local(store, carol(), "carol").await;
    insert_remote(store, dave(), "dave").await;
    store.set_suspended(bob(), true).await.unwrap();
    store.mark_account_deleted(carol(), NOTHING).await.unwrap();

    store.set_role(alice(), Role::Moderator).await.unwrap();

    let users = store.list_local_users().await.unwrap();

    let listed: Vec<_> = users
        .iter()
        .map(|user| (user.account.id, user.account.suspended, user.role))
        .collect();
    let expected = [
        (bob(), true, Role::Member),
        (alice(), false, Role::Moderator),
    ];
    assert_eq!(listed, expected);
}

async fn deleted_account_is_not_found_and_adds_nothing(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_remote(store, bob(), "bob").await;
    add_post(store, &post(1, alice(), None)).await;
    add_post(store, &post(2, bob(), None)).await;

    store.mark_account_deleted(bob(), NOTHING).await.unwrap();

    assert_eq!(store.find_account(bob()).await.unwrap(), None);
    assert_eq!(store.view_account(bob(), None).await.unwrap(), None);
    let handle = "@bob@remote.example".parse().unwrap();
    assert_eq!(store.find_account_by_handle(&handle).await.unwrap(), None);
    let found = store.find_post(PostId::from_i64(2), None).await.unwrap();
    assert_eq!(found, None);

    let is_saved = store.insert_post(&post(3, bob(), None), NOTHING).await;
    assert!(!is_saved.unwrap());
    for (follower, followee) in [(bob(), alice()), (alice(), bob())] {
        let follow = follow(1, follower, followee, FollowState::Accepted);
        assert!(!store.insert_follow(&follow, NOTHING).await.unwrap());
    }
    let reaction = reaction(1, bob(), 1, None);
    store.insert_reaction(&reaction, NOTHING).await.unwrap();
    let boost = boost(1, bob(), 1);
    store.insert_boost(&boost, NOTHING).await.unwrap();
    let liked = store.find_post(PostId::from_i64(1), None).await.unwrap();
    let liked = liked.unwrap();
    assert_eq!((liked.reactions.len(), liked.boosts), (0, 0));

    let saved = actor("https://remote.example/bob");
    let renewed = RemoteActor {
        public_key: vec![2],
        ..saved.clone()
    };
    let account = account(carol(), "bob", Some("remote.example"));
    let id = store.save_actor(&account, &renewed).await.unwrap();
    assert_eq!(id, bob());
    assert_eq!(store.find_actor(bob()).await.unwrap(), Some(saved));
    store.mark_account_deleted(alice(), NOTHING).await.unwrap();
    assert!(!insert_local(store, carol(), "alice").await);
}

async fn purge_removes_everything_of_an_account(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    let file = insert_media(store, "a", bob()).await;
    let theirs = Post {
        attachments: vec![Attachment::Stored {
            file: file.clone(),
            description: String::new(),
        }],
        ..post(1, bob(), None)
    };
    add_post(store, &theirs).await;
    add_post(store, &post(2, alice(), None)).await;
    let profile = Account {
        avatar: Some(carabiner_domain::Avatar::Stored(file.clone())),
        ..account(bob(), "bob", None)
    };
    store.update_profile(&profile, NOTHING).await.unwrap();
    for (id, account, post) in [(1, alice(), 1), (2, bob(), 2)] {
        let author = if account == bob() { alice() } else { bob() };
        let kind = NotificationKind::Boosted(PostId::from_i64(post));
        let effects = notify(id, author, account, kind);
        let boost = boost(id, account, post);
        store.insert_boost(&boost, effects).await.unwrap();
        let reaction = reaction(id, account, post, None);
        store.insert_reaction(&reaction, NOTHING).await.unwrap();
    }
    for (id, account, target) in [(1, alice(), bob()), (2, bob(), alice())] {
        let follow = follow(id, account, target, FollowState::Accepted);
        let effects = notify(10 + id, target, account, NotificationKind::Followed);
        store.insert_follow(&follow, effects).await.unwrap();
        let muted = Restriction {
            target: RestrictionTarget::Account(target),
            kind: RestrictionKind::Mute,
        };
        let inserted = store.insert_restriction(account, &muted, NOTHING);
        inserted.await.unwrap();
        let post = if account == bob() { 2 } else { 1 };
        let bookmark = bookmark(id, account, post);
        store.insert_bookmark(&bookmark).await.unwrap();
    }
    let host = Host::parse("remote.example").unwrap();
    let muted = host_restriction(&host, RestrictionKind::Mute);
    let inserted = store.insert_restriction(bob(), &muted, NOTHING);
    inserted.await.unwrap();

    for _ in 0..2 {
        store.mark_account_deleted(bob(), NOTHING).await.unwrap();
        store.purge_account(bob()).await.unwrap();
    }

    let own = store.find_post(PostId::from_i64(2), Some(alice())).await;
    let own = own.unwrap().unwrap();
    assert_eq!((own.reactions.len(), own.boosts), (0, 0));
    for (account, other) in [(alice(), bob()), (bob(), alice())] {
        assert_eq!(notification_ids(store, account).await, [] as [i64; 0]);
        assert_eq!(store.find_follow(account, other).await.unwrap(), None);
        assert_eq!(store.list_restrictions(account).await.unwrap(), []);
        assert_eq!(store.bookmarks(account, None, 10).await.unwrap(), []);
    }
    let boosted = store.find_boost(alice(), theirs.id).await.unwrap();
    assert_eq!(boosted, None);
    let unused = store.unused_media(UNIX_EPOCH + Duration::from_secs(1));
    assert_eq!(unused.await.unwrap(), [file.key]);
}

async fn every_event_is_announced_as_saved(store: &impl TestStore) {
    let follow = follow(1, alice(), bob(), FollowState::Pending);
    let accepted = Follow {
        state: FollowState::Accepted,
        ..follow
    };
    let events = [
        Event::PostPublished(PostId::from_i64(1)),
        Event::PostEdited(PostId::from_i64(1)),
        Event::PostDeleted {
            id: PostId::from_i64(1),
            author: alice(),
            visibility: Visibility::Direct,
            involved: vec![bob(), carol()],
        },
        Event::FollowRequested(follow),
        Event::FollowAccepted(accepted),
        Event::FollowRejected(accepted),
        Event::FollowCancelled(follow),
        Event::Reacted(reaction(1, alice(), 1, Some("👍"))),
        Event::ReactionCancelled(reaction(1, alice(), 1, None)),
        Event::Boosted(boost(1, alice(), 1)),
        Event::BoostCancelled(boost(1, alice(), 1)),
        Event::ProfileUpdated(alice()),
        Event::AccountDeleted(alice()),
    ];

    for event in &events {
        store.save_event(event.clone()).await.unwrap();
    }

    let announced = announced(store).await;
    assert_eq!(announced.len(), events.len());
    for event in &events {
        assert!(announced.contains(event), "{event:?}");
    }
}

async fn effects_are_saved_only_with_a_change(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    let saved_follow = follow(1, bob(), alice(), FollowState::Accepted);
    let mute = Restriction {
        target: RestrictionTarget::Account(carol()),
        kind: RestrictionKind::Mute,
    };
    insert_remote(store, carol(), "carol").await;
    let profile = account(bob(), "bob", None);
    let mut next = 0;
    let mut effects = || {
        next += 1;
        Effects {
            events: vec![Event::PostPublished(PostId::from_i64(next))],
            ..notify(next, alice(), carol(), NotificationKind::Followed)
        }
    };

    for _ in ["changes", "changes nothing"] {
        let post = post(1, bob(), None);
        store.insert_post(&post, effects()).await.unwrap();
        store.insert_follow(&saved_follow, effects()).await.unwrap();
        let reaction = reaction(1, bob(), 1, None);
        store.insert_reaction(&reaction, effects()).await.unwrap();
        let boost = boost(1, bob(), 1);
        store.insert_boost(&boost, effects()).await.unwrap();
        let restricted = store.insert_restriction(alice(), &mute, effects());
        restricted.await.unwrap();
    }
    // ミュートした相手からの通知は一覧に出ない
    store.delete_restriction(alice(), &mute).await.unwrap();
    assert_eq!(notification_ids(store, alice()).await, [5, 4, 3, 2, 1]);
    for _ in ["changes", "changes nothing"] {
        let reaction = carabiner_domain::ReactionId::from_i64(1);
        store.delete_reaction(reaction, effects()).await.unwrap();
        let boost = carabiner_domain::BoostId::from_i64(1);
        store.delete_boost(boost, effects()).await.unwrap();
        let follow = saved_follow.id;
        store.delete_follow(follow, effects()).await.unwrap();
        let post = PostId::from_i64(1);
        store.delete_post(post, effects()).await.unwrap();
        store.mark_account_deleted(bob(), effects()).await.unwrap();
        store.update_profile(&profile, effects()).await.unwrap();
    }

    let expected = [15, 14, 13, 12, 11, 5, 4, 3, 2, 1];
    assert_eq!(notification_ids(store, alice()).await, expected);
    let mut events: Vec<_> = announced(store)
        .await
        .into_iter()
        .map(|event| match event {
            Event::PostPublished(id) => id.as_i64(),
            event => panic!("unexpected event {event:?}"),
        })
        .collect();
    events.sort_unstable_by(|a, b| b.cmp(a));
    assert_eq!(events, expected);
}

async fn only_local_users_are_notified_of_others(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_remote(store, bob(), "bob").await;
    let kind = |id| NotificationKind::Mentioned(PostId::from_i64(id));
    let mut effects = notify(1, alice(), bob(), kind(1));
    // ID は宛先ごとに区別するので、ほかの宛先と重なってもよい
    let remote = notify(1, bob(), alice(), kind(1)).notifications;
    let own = notify(2, alice(), alice(), kind(1)).notifications;
    effects.notifications.extend(remote.into_iter().chain(own));

    let post = post(1, bob(), None);
    store.insert_post(&post, effects).await.unwrap();

    let views = store.list_notifications(alice(), None, 10).await.unwrap();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].notification.kind, kind(1));
    assert_eq!(views[0].actor.id, bob());
    assert_eq!(views[0].post.as_ref().unwrap().post, post);
    assert_eq!(notification_ids(store, bob()).await, [] as [i64; 0]);
}

async fn notification_disappears_with_its_cause(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    let id = PostId::from_i64(1);
    let mentioned = notify(1, alice(), bob(), NotificationKind::Mentioned(id));
    let post = post(1, bob(), None);
    store.insert_post(&post, mentioned).await.unwrap();
    let like = reaction(1, bob(), 1, None);
    let thumb = reaction(2, bob(), 1, Some("👍"));
    let boost = boost(1, bob(), 1);
    let follow = follow(1, bob(), alice(), FollowState::Accepted);
    let notify = |id, kind| notify(id, alice(), bob(), kind);
    for (notification, reaction) in [(2, &like), (3, &thumb)] {
        let kind = NotificationKind::Reacted(id, reaction.emoji.clone());
        let inserted = store.insert_reaction(reaction, notify(notification, kind));
        inserted.await.unwrap();
    }
    let boosted = notify(4, NotificationKind::Boosted(id));
    store.insert_boost(&boost, boosted).await.unwrap();
    let followed = notify(5, NotificationKind::Followed);
    store.insert_follow(&follow, followed).await.unwrap();

    store.delete_reaction(like.id, NOTHING).await.unwrap();
    assert_eq!(notification_ids(store, alice()).await, [5, 4, 3, 1]);
    store.delete_boost(boost.id, NOTHING).await.unwrap();
    assert_eq!(notification_ids(store, alice()).await, [5, 3, 1]);
    store.delete_follow(follow.id, NOTHING).await.unwrap();
    assert_eq!(notification_ids(store, alice()).await, [3, 1]);
    store.delete_post(id, NOTHING).await.unwrap();
    assert_eq!(notification_ids(store, alice()).await, [] as [i64; 0]);
}

async fn post_is_returned_as_saved_with_its_counts(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    let file = insert_media(store, "a", alice()).await;
    let mut post = Post {
        body: RichText::new(
            "@bob".to_owned(),
            vec![Span {
                start: 0,
                end: 4,
                kind: SpanKind::Mention(bob()),
            }],
        ),
        visibility: Visibility::Followers,
        mentions: vec![alice(), bob()],
        attachments: vec![Attachment::Stored {
            file,
            description: "stored".to_owned(),
        }],
        warning: Some("spoiler".to_owned()),
        is_partial: true,
        published_at: UNIX_EPOCH - Duration::from_millis(1_234),
        edited_at: Some(UNIX_EPOCH),
        origin_url: WebUrl::parse("https://remote.example/posts/1"),
        ..post(1, alice(), Some(9))
    };
    post.attachments.extend(
        [
            carabiner_domain::AttachmentKind::Image,
            carabiner_domain::AttachmentKind::Video,
            carabiner_domain::AttachmentKind::Audio,
            carabiner_domain::AttachmentKind::Other,
        ]
        .map(|kind| Attachment::Remote {
            url: WebUrl::parse("https://remote.example/file").unwrap(),
            kind,
            description: "remote".to_owned(),
        }),
    );
    add_post(store, &post).await;
    let like = reaction(1, bob(), 1, None);
    let thumb = reaction(2, bob(), 1, Some("👍"));
    for reaction in [&like, &thumb, &reaction(3, alice(), 1, None)] {
        store.insert_reaction(reaction, NOTHING).await.unwrap();
    }
    let boost = boost(1, bob(), 1);
    store.insert_boost(&boost, NOTHING).await.unwrap();

    for reaction in [like, thumb] {
        let found = store.find_reaction(bob(), post.id, reaction.emoji.as_ref());
        assert_eq!(found.await.unwrap(), Some(reaction));
    }
    let found = store.find_boost(bob(), post.id).await.unwrap();
    assert_eq!(found, Some(boost));
    for (viewer, reacted_like, reacted_thumb, boosted) in [
        (Some(alice()), true, false, false),
        (Some(bob()), true, true, true),
        (None, false, false, false),
    ] {
        let view = store.find_post(post.id, viewer).await.unwrap().unwrap();
        assert_eq!(view.post, post);
        assert_eq!(view.author.id, alice());
        let reactions: Vec<_> = view
            .reactions
            .iter()
            .map(|r| (r.emoji.as_ref().map(Emoji::as_str), r.count, r.by_viewer))
            .collect();
        let expected = [(None, 2, reacted_like), (Some("👍"), 1, reacted_thumb)];
        assert_eq!(reactions, expected, "{viewer:?}");
        assert_eq!((view.boosts, view.boosted_by_viewer), (1, boosted));
    }
}

async fn edit_replaces_only_what_an_edit_can_change(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    let remote_image = |name: &str| Attachment::Remote {
        url: WebUrl::parse(&format!("https://remote.example/{name}")).unwrap(),
        kind: carabiner_domain::AttachmentKind::Image,
        description: name.to_owned(),
    };
    let original = Post {
        warning: Some("spoiler".to_owned()),
        mentions: vec![alice()],
        attachments: vec![remote_image("one"), remote_image("two")],
        ..post(1, alice(), None)
    };
    add_post(store, &original).await;
    store
        .insert_boost(&boost(1, bob(), 1), NOTHING)
        .await
        .unwrap();
    let edited = Post {
        warning: None,
        body: RichText::new("edited".to_owned(), Vec::new()),
        mentions: vec![bob()],
        attachments: vec![remote_image("three")],
        is_partial: true,
        edited_at: Some(UNIX_EPOCH + Duration::from_secs(1)),
        ..original
    };
    let given = Post {
        visibility: Visibility::Direct,
        published_at: UNIX_EPOCH + Duration::from_secs(9),
        ..edited.clone()
    };

    store.update_post(&given, NOTHING).await.unwrap();

    let view = store.find_post(edited.id, None).await.unwrap().unwrap();
    assert_eq!((view.post, view.boosts), (edited, 1));
}

async fn only_posts_related_to_this_instance_are_relevant(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    for (id, username) in [(bob(), "bob"), (carol(), "carol"), (dave(), "dave")] {
        insert_remote(store, id, username).await;
    }
    for follow in [
        follow(1, alice(), bob(), FollowState::Accepted),
        follow(2, alice(), carol(), FollowState::Pending),
        follow(3, bob(), carol(), FollowState::Accepted),
    ] {
        store.insert_follow(&follow, NOTHING).await.unwrap();
    }
    store
        .insert_post(&post(10, bob(), Some(9)), NOTHING)
        .await
        .unwrap();
    let mentioning = |mentions: &[AccountId]| Post {
        mentions: mentions.to_vec(),
        ..post(20, carol(), Some(19))
    };

    for (case, post, expected) in [
        ("author has a local follower", post(20, bob(), None), true),
        (
            "mentions a local account",
            mentioning(&[dave(), alice()]),
            true,
        ),
        ("replies to a saved post", post(20, carol(), Some(10)), true),
        ("a saved post replies to it", post(9, carol(), None), true),
        (
            "mentions only remote ones",
            mentioning(&[bob(), dave()]),
            false,
        ),
        (
            "only a pending local follower",
            post(20, carol(), None),
            false,
        ),
    ] {
        assert_eq!(store.is_relevant(&post).await.unwrap(), expected, "{case}");
    }
}

async fn deleted_received_post_cannot_be_saved_later(store: &impl TestStore) {
    insert_remote(store, alice(), "alice").await;
    insert_remote(store, bob(), "bob").await;
    let delete = async |id, author| {
        let deleted = store.delete_received_post(PostId::from_i64(id), author);
        deleted.await.unwrap();
    };
    let save = async |id| {
        let is_saved = store.insert_post(&post(id, alice(), None), NOTHING).await;
        is_saved.unwrap()
    };

    assert!(save(1).await);
    delete(1, bob()).await;
    assert!(!save(1).await, "another author must not delete a post");
    delete(1, alice()).await;
    let found = store.find_post(PostId::from_i64(1), None).await.unwrap();
    assert_eq!(found, None);
    assert!(!save(1).await);

    delete(2, alice()).await;
    assert!(!save(2).await);
    delete(3, bob()).await;
    assert!(save(3).await);
}

async fn involved_accounts_are_returned_once(store: &impl TestStore) {
    let accounts = [(alice(), "alice"), (bob(), "bob"), (carol(), "carol")];
    for (id, username) in accounts.into_iter().chain([(dave(), "dave")]) {
        insert_local(store, id, username).await;
    }
    let mentioning = Post {
        mentions: vec![alice()],
        ..post(1, dave(), None)
    };
    add_post(store, &mentioning).await;
    add_post(store, &post(2, alice(), Some(1))).await;
    let reaction = reaction(1, bob(), 1, None);
    store.insert_reaction(&reaction, NOTHING).await.unwrap();
    for (id, account) in [(1, bob()), (2, carol())] {
        let boost = boost(id, account, 1);
        store.insert_boost(&boost, NOTHING).await.unwrap();
    }

    let involved = store.involved_accounts(mentioning.id).await;

    let mut involved = involved.unwrap();
    involved.sort_unstable();
    assert_eq!(involved, [alice(), bob(), carol()]);
}

async fn thread_contains_ancestors_and_replies_once(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    for (id, in_reply_to) in [
        (1, Some(99)),
        (2, Some(1)),
        (3, Some(2)),
        (4, Some(1)),
        (5, None),
        // 互いに返信し合う投稿
        (11, Some(12)),
        (12, Some(11)),
        (13, Some(12)),
    ] {
        add_post(store, &post(id, alice(), in_reply_to)).await;
    }

    for (id, limit, expected) in [
        (1, 9, &[1, 2, 3, 4][..]),
        (3, 9, &[1, 2, 3]),
        (13, 9, &[11, 12, 13]),
        // 多すぎるときは、近いものを選ぶ
        (3, 4, &[2, 3]),
        (1, 3, &[1, 2, 4]),
    ] {
        let thread = store.find_thread(PostId::from_i64(id), None, limit);
        let thread = thread.await.unwrap();
        assert_eq!(thread.omits_ancestors, (id, limit) == (3, 4));
        assert_eq!(thread.omits_replies, (id, limit) == (1, 3));
        let mut ids: Vec<_> = thread
            .posts
            .iter()
            .map(|view| view.post.id.as_i64())
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, expected);
    }
}

async fn home_timeline_pages_through_posts_and_boosts(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    for (id, username) in [(bob(), "bob"), (carol(), "carol"), (dave(), "dave")] {
        insert_remote(store, id, username).await;
    }
    add_follow(store, 1, alice(), bob()).await;
    let pending = follow(2, alice(), carol(), FollowState::Pending);
    store.insert_follow(&pending, NOTHING).await.unwrap();
    add_follow(store, 3, dave(), alice()).await;
    for (id, author) in [
        (1, bob()),
        (2, alice()),
        (3, carol()),
        (4, dave()),
        (5, bob()),
    ] {
        add_post(store, &post(id, author, None)).await;
    }
    let followers_only = Post {
        visibility: Visibility::Followers,
        ..post(6, dave(), None)
    };
    add_post(store, &followers_only).await;
    // 見えない投稿のブーストが続いても、より古い項目でページを埋める
    for (id, account, post) in [
        (7, bob(), 3),
        (8, carol(), 1),
        (9, bob(), 1),
        (10, bob(), 6),
        (11, alice(), 5),
    ] {
        let boost = boost(id, account, post);
        store.insert_boost(&boost, NOTHING).await.unwrap();
    }

    let mut pages = Vec::new();
    let mut before = None;
    loop {
        let page = store.home_timeline(alice(), before, 2).await.unwrap();
        let Some(last) = page.last() else { break };
        before = Some(last.position);
        pages.push(positions(&page));
        for entry in page {
            let boost = [(7, 3), (9, 1)]
                .into_iter()
                .find(|(id, _)| *id == entry.position.as_i64());
            let shown = boost.map_or(entry.position.as_i64(), |(_, post)| post);
            assert_eq!(entry.view.post.id.as_i64(), shown);
            let booster = entry.boosted_by.map(|account| account.id);
            assert_eq!(booster, boost.map(|_| bob()));
        }
    }

    assert_eq!(pages, [vec![9, 7], vec![5, 2], vec![1]]);
    let all = store.home_timeline(alice(), None, 5).await.unwrap();
    assert_eq!(positions(&all), [9, 7, 5, 2, 1]);
    let before = Some(carabiner_domain::Position::from_i64(9));
    let own = store
        .account_timeline(bob(), None, before, 2)
        .await
        .unwrap();
    assert_eq!(positions(&own), [7, 5]);
}

async fn local_timeline_contains_public_posts_of_this_instance(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    insert_local(store, carol(), "carol").await;
    insert_remote(store, dave(), "dave").await;
    let muted = Restriction {
        target: RestrictionTarget::Account(carol()),
        kind: RestrictionKind::Mute,
    };
    let inserted = store.insert_restriction(alice(), &muted, NOTHING);
    inserted.await.unwrap();
    for (id, author, visibility) in [
        (1, bob(), Visibility::Public),
        (2, alice(), Visibility::Public),
        (3, bob(), Visibility::Unlisted),
        (4, alice(), Visibility::Followers),
        (5, carol(), Visibility::Public),
        (6, dave(), Visibility::Public),
        (7, bob(), Visibility::Public),
    ] {
        let post = Post {
            visibility,
            ..post(id, author, None)
        };
        add_post(store, &post).await;
    }
    let boost = boost(8, bob(), 6);
    store.insert_boost(&boost, NOTHING).await.unwrap();

    let page = store.local_timeline(alice(), None, 2).await.unwrap();
    assert_eq!(positions(&page), [7, 2]);
    let before = Some(page[1].position);
    let rest = store.local_timeline(alice(), before, 9).await.unwrap();
    assert_eq!(positions(&rest), [1]);
}

async fn bookmarks_are_listed_in_the_order_they_were_added(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    for id in [1, 2, 3] {
        add_post(store, &post(id, bob(), None)).await;
    }
    for (id, account, post) in [
        (1, alice(), 3),
        (2, alice(), 1),
        (3, bob(), 2),
        (4, alice(), 3),
    ] {
        let bookmark = bookmark(id, account, post);
        store.insert_bookmark(&bookmark).await.unwrap();
    }

    let page = store.bookmarks(alice(), None, 1).await.unwrap();
    assert_eq!(positions(&page), [2]);
    assert_eq!(page[0].view.post.id, PostId::from_i64(1));
    assert!(page[0].view.bookmarked_by_viewer);
    let before = Some(page[0].position);
    let rest = store.bookmarks(alice(), before, 9).await.unwrap();
    assert_eq!(positions(&rest), [1]);
    let unmarked = store.find_post(PostId::from_i64(2), Some(alice())).await;
    assert!(!unmarked.unwrap().unwrap().bookmarked_by_viewer);

    let removed = store.delete_bookmark(alice(), PostId::from_i64(1));
    removed.await.unwrap();
    let remaining = store.bookmarks(alice(), None, 9).await.unwrap();
    assert_eq!(positions(&remaining), [1]);
}

async fn follows_are_listed_by_state_and_direction(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    for (id, username) in [(bob(), "bob"), (carol(), "carol"), (dave(), "dave")] {
        insert_remote(store, id, username).await;
    }
    for follow in [
        follow(1, bob(), alice(), FollowState::Accepted),
        follow(2, carol(), alice(), FollowState::Accepted),
        follow(3, dave(), alice(), FollowState::Pending),
        follow(4, alice(), dave(), FollowState::Accepted),
        follow(5, alice(), bob(), FollowState::Pending),
    ] {
        store.insert_follow(&follow, NOTHING).await.unwrap();
    }
    let ids = |entries: Vec<carabiner_domain::FollowEntry>| -> Vec<_> {
        let ids = entries.into_iter().map(|e| (e.id.as_i64(), e.account.id));
        ids.collect()
    };

    let page = store.list_followers(alice(), None, 1).await.unwrap();
    let before = Some(page[0].id);
    assert_eq!(ids(page), [(2, carol())]);
    let rest = store.list_followers(alice(), before, 9).await.unwrap();
    assert_eq!(ids(rest), [(1, bob())]);
    let following = store.list_following(alice(), None, 9).await.unwrap();
    assert_eq!(ids(following), [(4, dave())]);
    let requests = store.list_follow_requests(alice(), 9).await.unwrap();
    assert_eq!(ids(requests), [(3, dave())]);
}

async fn lists_contain_only_posts_visible_to_viewer(store: &impl TestStore) {
    let [author, follower, pending, mentioned, stranger, blocked] =
        [1, 2, 3, 4, 5, 6].map(AccountId::from_i64);
    let [booster, on_blocked_host, on_muted_host] = [7, 8, 9].map(AccountId::from_i64);
    let local = [author, follower, pending, mentioned, stranger, blocked];
    for id in local {
        insert_local(store, id, &format!("user{}", id.as_i64())).await;
    }
    insert_remote(store, booster, "booster").await;
    // ミュートした相手には、何も起こらない
    for (account, on_host, host, kind) in [
        (
            blocked,
            on_blocked_host,
            "blocked.example",
            RestrictionKind::Block,
        ),
        (
            stranger,
            on_muted_host,
            "muted.example",
            RestrictionKind::Mute,
        ),
    ] {
        let remote = self::account(on_host, "user", Some(host));
        let actor = actor(&format!("https://{host}/user"));
        store.save_actor(&remote, &actor).await.unwrap();
        for restriction in [
            Restriction {
                target: RestrictionTarget::Account(account),
                kind,
            },
            host_restriction(&Host::parse(host).unwrap(), kind),
        ] {
            let inserted = store.insert_restriction(author, &restriction, NOTHING);
            inserted.await.unwrap();
        }
    }
    for (id, follower) in [(1, follower), (2, blocked), (3, on_blocked_host)] {
        add_follow(store, id, follower, author).await;
    }
    let follow = follow(4, pending, author, FollowState::Pending);
    store.insert_follow(&follow, NOTHING).await.unwrap();
    for (id, visibility, mentions) in [
        (1, Visibility::Public, vec![]),
        (2, Visibility::Unlisted, vec![]),
        (3, Visibility::Followers, vec![]),
        (4, Visibility::Followers, vec![mentioned]),
        (5, Visibility::Direct, vec![mentioned]),
    ] {
        let post = Post {
            visibility,
            mentions,
            ..post(id, author, None)
        };
        let kind = NotificationKind::Mentioned(post.id);
        let notifications = local
            .iter()
            .flat_map(|viewer| notify(id, *viewer, booster, kind.clone()).notifications)
            .collect();
        let effects = Effects {
            notifications,
            ..NOTHING
        };
        store.insert_post(&post, effects).await.unwrap();
        if visibility.is_open() {
            let boost = boost(id, booster, id);
            store.insert_boost(&boost, NOTHING).await.unwrap();
        }
    }

    for (viewer, expected) in [
        (None, &[2, 1][..]),
        (Some(author), &[5, 4, 3, 2, 1]),
        (Some(follower), &[4, 3, 2, 1]),
        (Some(pending), &[2, 1]),
        (Some(mentioned), &[5, 4, 2, 1]),
        (Some(stranger), &[2, 1]),
        (Some(blocked), &[]),
        (Some(on_blocked_host), &[]),
        (Some(on_muted_host), &[2, 1]),
    ] {
        let mut visible = Vec::new();
        for id in [5, 4, 3, 2, 1] {
            let view = store.find_post(PostId::from_i64(id), viewer).await;
            if view.unwrap().unwrap().is_visible_to(viewer) {
                visible.push(id);
            }
        }
        assert_eq!(visible, expected, "{viewer:?}");
        let boosted: Vec<_> = expected.iter().copied().filter(|id| *id <= 2).collect();
        for (account, expected) in [(author, expected), (booster, &boosted)] {
            for limit in [1, 10] {
                let entries = store.account_timeline(account, viewer, None, limit).await;
                let entries = positions(&entries.unwrap());
                let expected: Vec<_> = expected.iter().copied().take(limit as usize).collect();
                assert_eq!(entries, expected, "timeline of {account:?} for {viewer:?}");
            }
        }
        if let Some(viewer) = viewer.filter(|viewer| local.contains(viewer)) {
            assert_eq!(notification_ids(store, viewer).await, expected);
        }
    }
}

async fn hidden_accounts_are_left_out_of_lists(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    insert_remote(store, carol(), "carol").await;
    add_follow(store, 1, alice(), bob()).await;
    for (id, author) in [(1, bob()), (2, carol())] {
        let kind = NotificationKind::Mentioned(PostId::from_i64(id));
        let effects = notify(id, alice(), author, kind);
        let post = post(id, author, None);
        store.insert_post(&post, effects).await.unwrap();
    }
    for (id, account, post) in [(3, bob(), 2), (4, carol(), 1)] {
        let kind = NotificationKind::Boosted(PostId::from_i64(post));
        let boost = boost(id, account, post);
        let effects = notify(id, alice(), account, kind);
        store.insert_boost(&boost, effects).await.unwrap();
    }
    let host = Host::parse("remote.example").unwrap();
    // 隠れた項目があっても、より古い項目で 1 件のページを埋める
    let assert_lists = async |case: &str, home: &[i64], notified: &[i64], theirs: &[i64]| {
        for limit in [1, 9] {
            let page = |ids: &[i64]| -> Vec<_> { ids.iter().copied().take(limit).collect() };
            let limit = u32::try_from(limit).unwrap();
            let entries = store.home_timeline(alice(), None, limit).await.unwrap();
            assert_eq!(positions(&entries), page(home), "{case}");
            let views = store.list_notifications(alice(), None, limit).await;
            let ids = views
                .unwrap()
                .into_iter()
                .map(|v| v.notification.id.as_i64());
            assert_eq!(ids.collect::<Vec<_>>(), page(notified), "{case}");
            let entries = store.account_timeline(carol(), Some(alice()), None, limit);
            assert_eq!(positions(&entries.await.unwrap()), page(theirs), "{case}");
        }
    };
    let assert_gone = async |case| {
        assert_lists(case, &[1], &[1], &[]).await;
        let boosts = store.account_timeline(bob(), None, None, 1).await.unwrap();
        assert_eq!(positions(&boosts), [1], "{case}");
        let hidden = store.find_post(PostId::from_i64(2), None).await.unwrap();
        assert_eq!(hidden, None, "{case}");
    };

    for target in [
        RestrictionTarget::Account(carol()),
        RestrictionTarget::Host(host.clone()),
    ] {
        for kind in [RestrictionKind::Mute, RestrictionKind::Block] {
            let target = target.clone();
            let restriction = Restriction { target, kind };
            let inserted = store.insert_restriction(alice(), &restriction, NOTHING);
            inserted.await.unwrap();
            let follow = follow(2, alice(), carol(), FollowState::Accepted);
            store.insert_follow(&follow, NOTHING).await.unwrap();

            assert_lists("restricted", &[1], &[3, 1], &[4, 2]).await;
            let listed = store.list_restrictions(alice()).await.unwrap();
            assert_eq!(listed, std::slice::from_ref(&restriction));

            let deleted = store.delete_restriction(alice(), &restriction);
            deleted.await.unwrap();
            assert_lists("lifted", &[4, 3, 2, 1], &[4, 3, 2, 1], &[4, 2]).await;
        }
    }
    store.set_suspended(carol(), true).await.unwrap();
    assert_gone("suspended").await;
    store.set_suspended(carol(), false).await.unwrap();
    assert_lists("unsuspended", &[4, 3, 2, 1], &[4, 3, 2, 1], &[4, 2]).await;
    store.block_host(&host).await.unwrap();
    assert_gone("host blocked").await;
    store.unblock_host(&host).await.unwrap();
    // 外れたフォローは戻らない
    assert_lists("host unblocked", &[3, 1], &[4, 3, 2, 1], &[4, 2]).await;
    store.mark_account_deleted(carol(), NOTHING).await.unwrap();
    assert_gone("deleted").await;
}

async fn host_restrictions_reach_the_hosts_they_cover(store: &impl TestStore) {
    let hosts = [
        "evil.example",
        "a.evil.example",
        "evil.example:8443",
        "a.evil.example:8443",
        "evil.example:84",
        "notevil.example",
        "evil.example.org",
    ]
    .map(|host| Host::parse(host).unwrap());
    insert_local(store, alice(), "alice").await;
    add_post(store, &post(1, alice(), None)).await;
    let accounts: Vec<_> = (10..)
        .zip(&hosts)
        .map(|(id, host)| (AccountId::from_i64(id), host))
        .collect();
    let mut all_notifications = Vec::new();
    for (id, host) in &accounts {
        let account = account(*id, "user", Some(host.as_str()));
        let actor = actor(&format!("https://{}/user", host.as_str()));
        store.save_actor(&account, &actor).await.unwrap();
        let post = post(id.as_i64(), *id, None);
        let kind = NotificationKind::Mentioned(post.id);
        let notification = notify(id.as_i64(), alice(), *id, kind);
        store.insert_post(&post, notification).await.unwrap();
        all_notifications.push(id.as_i64());
    }
    let follow_all = async || {
        for (id, _) in &accounts {
            for (follow_id, follower, followee) in [
                (id.as_i64(), alice(), *id),
                (id.as_i64() + 100, *id, alice()),
            ] {
                let follow = follow(follow_id, follower, followee, FollowState::Accepted);
                store.insert_follow(&follow, NOTHING).await.unwrap();
            }
        }
    };
    let follow_count = async |account| {
        let between = RestrictionTarget::Account(account);
        let follows = store.find_follows_between(alice(), &between).await;
        follows.unwrap().len()
    };

    for restricted in &hosts {
        let covers = |id: i64| {
            let host = accounts.iter().find(|(account, _)| account.as_i64() == id);
            host.is_some_and(|(_, host)| restricted.covers(host))
        };
        let mut open: Vec<_> = all_notifications.clone();
        open.retain(|id| !covers(*id));
        open.reverse();
        follow_all().await;

        let target = RestrictionTarget::Host(restricted.clone());
        let between = store.find_follows_between(alice(), &target).await.unwrap();
        assert_eq!(between.len(), 2 * (hosts.len() - open.len()));
        let mute = host_restriction(restricted, RestrictionKind::Mute);
        let muted = store.insert_restriction(alice(), &mute, NOTHING);
        muted.await.unwrap();
        let home = store.home_timeline(alice(), None, 100).await.unwrap();
        let mut expected_home = open.clone();
        expected_home.push(1);
        assert_eq!(positions(&home), expected_home, "{restricted:?}");
        assert_eq!(notification_ids(store, alice()).await, open);
        for (id, host) in &accounts {
            assert_eq!(follow_count(*id).await, 2, "a mute must keep follows");
            let post = store.find_post(PostId::from_i64(id.as_i64()), Some(alice()));
            let hides = post.await.unwrap().unwrap().relation.hides;
            assert_eq!(hides, restricted.covers(host), "{restricted:?} {host:?}");
        }
        store.delete_restriction(alice(), &mute).await.unwrap();

        let block = host_restriction(restricted, RestrictionKind::Block);
        let blocked = store.insert_restriction(alice(), &block, NOTHING);
        blocked.await.unwrap();
        for (id, host) in &accounts {
            let is_covered = restricted.covers(host);
            let case = format!("{restricted:?} {host:?}");
            assert_eq!(follow_count(*id).await == 0, is_covered, "{case}");
            for (one, other) in [(alice(), *id), (*id, alice())] {
                let is_blocked = store.is_blocked_between(one, other).await.unwrap();
                assert_eq!(is_blocked, is_covered, "{case}");
            }
            let own = store.find_post(PostId::from_i64(1), Some(*id)).await;
            let relation = own.unwrap().unwrap().relation;
            assert_eq!(relation.blocked_by, is_covered, "{case}");
            let own = store.account_timeline(alice(), Some(*id), None, 9).await;
            assert_eq!(own.unwrap().is_empty(), is_covered, "{case}");
        }
        store.delete_restriction(alice(), &block).await.unwrap();

        follow_all().await;
        store.block_host(restricted).await.unwrap();
        let listed = store.blocked_hosts().await.unwrap();
        assert_eq!(listed, std::slice::from_ref(restricted));
        assert_eq!(notification_ids(store, alice()).await, open);
        for (id, host) in &accounts {
            let is_covered = restricted.covers(host);
            let case = format!("{restricted:?} {host:?}");
            assert_eq!(follow_count(*id).await == 0, is_covered, "{case}");
            let post = store.find_post(PostId::from_i64(id.as_i64()), None).await;
            assert_eq!(post.unwrap().is_none(), is_covered, "{case}");
            let entries = store.account_timeline(*id, None, None, 9).await;
            assert_eq!(entries.unwrap().is_empty(), is_covered, "{case}");
        }
        store.unblock_host(restricted).await.unwrap();
    }
}

async fn unused_media_are_listed_and_found_only_by_the_owner(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    let attached = insert_media(store, "a", alice()).await;
    let avatar = insert_media(store, "b", alice()).await;
    let unused = insert_media(store, "c", alice()).await;
    let post = Post {
        attachments: vec![Attachment::Stored {
            file: attached,
            description: String::new(),
        }],
        ..post(1, alice(), None)
    };
    add_post(store, &post).await;
    let profile = Account {
        avatar: Some(carabiner_domain::Avatar::Stored(avatar)),
        ..account(alice(), "alice", None)
    };
    store.update_profile(&profile, NOTHING).await.unwrap();

    for (key, is_used) in [("a", true), ("b", true), ("c", false)] {
        let key = carabiner_domain::MediaKey::parse(&key.repeat(32)).unwrap();
        for (viewer, is_found) in [
            (None, is_used),
            (Some(bob()), is_used),
            (Some(alice()), true),
        ] {
            let found = store.find_media(&key, viewer).await.unwrap();
            assert_eq!(found.is_some(), is_found, "{key:?} {viewer:?}");
        }
    }
    let after_upload = UNIX_EPOCH + Duration::from_millis(1);
    let listed = store.unused_media(after_upload).await.unwrap();
    assert_eq!(listed, std::slice::from_ref(&unused.key));
    assert_eq!(store.unused_media(UNIX_EPOCH).await.unwrap(), []);
    store.delete_media(&unused.key).await.unwrap();
    assert_eq!(store.unused_media(after_upload).await.unwrap(), []);
}

async fn upload_beyond_the_total_is_not_saved(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    for (digit, owner) in [("a", alice()), ("b", alice()), ("c", bob())] {
        insert_media(store, digit, owner).await;
    }
    assert_eq!(store.total_upload_bytes(alice()).await.unwrap(), 20);

    for (max_total, is_saved) in [(29, false), (30, true)] {
        let media = carabiner_domain::Media {
            file: StoredMedia {
                key: carabiner_domain::MediaKey::parse(&"d".repeat(32)).unwrap(),
                format: carabiner_domain::MediaFormat::Mp4,
            },
            owner: alice(),
            size: 10,
            uploaded_at: UNIX_EPOCH,
        };
        let inserted = store.insert_media(&media, Some(max_total)).await;
        assert_eq!(inserted.unwrap(), is_saved, "{max_total}");
        let found = store.find_media(&media.file.key, Some(alice())).await;
        assert_eq!(found.unwrap().is_some(), is_saved, "{max_total}");
    }
}

async fn settings_are_default_until_saved(store: &impl TestStore) {
    let default = carabiner_domain::Settings::default();
    assert_eq!(store.settings().await.unwrap(), default);

    let changed = carabiner_domain::Settings {
        max_upload_bytes: 1,
        max_total_upload_bytes: Some(2),
        registration: carabiner_domain::RegistrationMode::Approval,
        only_allowed_hosts: true,
        description: "description".to_owned(),
        rules: "rules".to_owned(),
    };
    for settings in [changed, default] {
        store.save_settings(&settings).await.unwrap();
        assert_eq!(store.settings().await.unwrap(), settings);
    }
}

async fn actor_keeps_its_id_when_saved_again(store: &impl TestStore) {
    insert_remote(store, bob(), "bob").await;
    let renamed = account(carol(), "robert", Some("remote.example"));
    let updated = RemoteActor {
        shared_inbox: Some("https://remote.example/inbox".to_owned()),
        followers: Some("https://remote.example/bob/followers".to_owned()),
        key_id: "https://remote.example/bob#new-key".to_owned(),
        public_key: vec![2],
        fetched_at: UNIX_EPOCH + Duration::from_millis(1_234),
        ..actor("https://remote.example/bob")
    };

    let id = store.save_actor(&renamed, &updated).await.unwrap();

    assert_eq!(id, bob());
    assert_eq!(
        store.find_account(bob()).await.unwrap(),
        Some(Account {
            id: bob(),
            ..renamed
        })
    );
    assert_eq!(
        store.find_actor(bob()).await.unwrap().as_ref(),
        Some(&updated)
    );
    let by_new_key = store.find_account_id_by_key(&updated.key_id).await.unwrap();
    let by_old_key = store
        .find_account_id_by_key("https://remote.example/bob#key")
        .await
        .unwrap();
    assert_eq!(by_new_key, Some(bob()));
    assert_eq!(by_old_key, None);
}

async fn post_id_belongs_to_one_uri(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    store
        .insert_post(&post(1, alice(), None), NOTHING)
        .await
        .unwrap();
    let reserve = async |uri, id| {
        store
            .reserve_post_id(uri, PostId::from_i64(id))
            .await
            .unwrap()
            .map(PostId::as_i64)
    };

    assert_eq!(reserve("https://remote.example/a", 1).await, None);
    assert_eq!(reserve("https://remote.example/a", 2).await, Some(2));
    assert_eq!(reserve("https://remote.example/a", 3).await, Some(2));
    assert_eq!(reserve("https://remote.example/b", 2).await, None);
    let find = async |uri| store.find_post_id(uri).await.unwrap().map(PostId::as_i64);
    assert_eq!(find("https://remote.example/a").await, Some(2));
    assert_eq!(find("https://remote.example/b").await, None);
    let uri = store.find_post_uri(PostId::from_i64(2)).await.unwrap();
    assert_eq!(uri.as_deref(), Some("https://remote.example/a"));
}

async fn inboxes_are_returned_once(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    add_follow(store, 1, bob(), alice()).await;
    let shared = "https://shared.example/inbox";
    let shared_inbox = Some(shared.to_owned());
    for (id, shared_inbox) in [
        (3, shared_inbox.clone()),
        (4, shared_inbox),
        (5, None),
        (6, None),
        (7, None),
        (9, None),
        (10, None),
        (11, None),
        (12, None),
        (13, None),
        (14, None),
        (15, None),
    ] {
        let actor = RemoteActor {
            shared_inbox,
            ..actor(&format!("https://remote.example/{id}"))
        };
        let account = account(AccountId::from_i64(id), "user", Some("remote.example"));
        store.save_actor(&account, &actor).await.unwrap();
    }
    for id in [3, 4, 5] {
        add_follow(store, id, AccountId::from_i64(id), alice()).await;
    }
    let pending = follow(6, AccountId::from_i64(6), alice(), FollowState::Pending);
    store.insert_follow(&pending, NOTHING).await.unwrap();
    add_follow(store, 7, alice(), AccountId::from_i64(7)).await;
    add_follow(store, 8, alice(), AccountId::from_i64(4)).await;
    // フォローはなくても、投稿を通じて関わったアカウント
    let [mentioned, replying, reacting, boosting, reacted, boosted] =
        [10, 11, 12, 13, 14, 15].map(AccountId::from_i64);
    let mentioning = Post {
        mentions: vec![mentioned],
        ..post(1, alice(), None)
    };
    add_post(store, &mentioning).await;
    add_post(store, &post(2, replying, Some(1))).await;
    add_post(store, &post(3, reacted, None)).await;
    add_post(store, &post(4, boosted, None)).await;
    for (id, account, post) in [(1, reacting, 1), (2, alice(), 3)] {
        let reaction = reaction(id, account, post, None);
        store.insert_reaction(&reaction, NOTHING).await.unwrap();
    }
    for (id, account, post) in [(1, boosting, 1), (2, alice(), 4)] {
        let boost = boost(id, account, post);
        store.insert_boost(&boost, NOTHING).await.unwrap();
    }

    let mut followers = store.follower_inboxes(alice()).await.unwrap();
    let mut related = store.related_inboxes(alice()).await.unwrap();

    followers.sort_unstable();
    related.sort_unstable();
    let inbox = |id| format!("https://remote.example/{id}/inbox");
    assert_eq!(followers, [&inbox(5), shared]);
    let mut expected = [5, 6, 7, 10, 11, 12, 13, 14, 15].map(inbox).to_vec();
    expected.push(shared.to_owned());
    expected.sort_unstable();
    assert_eq!(related, expected);
}

async fn signing_key_and_follow_uri_are_kept(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_remote(store, bob(), "bob").await;

    for (signer, key) in [(Signer::Instance, 1), (Signer::Account(alice()), 2)] {
        assert_eq!(store.find_signing_key(signer).await.unwrap(), None);
        for new_key in [key, key + 10] {
            let saved = store.save_signing_key(signer, vec![new_key]).await.unwrap();
            assert_eq!(saved, [key], "the first key must be kept");
        }
    }
    add_follow(store, 1, bob(), alice()).await;
    for uri in ["https://remote.example/old", "https://remote.example/new"] {
        store.save_follow_uri(bob(), alice(), uri).await.unwrap();
    }
    let follow = carabiner_domain::FollowId::from_i64(1);
    store.delete_follow(follow, NOTHING).await.unwrap();
    let uri = store.find_follow_uri(bob(), alice()).await.unwrap();
    assert_eq!(uri.as_deref(), Some("https://remote.example/new"));
}

async fn cancelled_activity_is_accepted_again_only_if_it_is_a_follow(store: &impl TestStore) {
    insert_remote(store, alice(), "alice").await;
    insert_remote(store, bob(), "bob").await;
    let post = PostId::from_i64(1);
    let activities = [
        ReceivedActivity::Follow {
            follower: alice(),
            followee: bob(),
        },
        ReceivedActivity::Reaction {
            account: alice(),
            post,
            emoji: Emoji::parse("👍"),
        },
        ReceivedActivity::Boost {
            account: alice(),
            post,
        },
    ];

    let cancel = async |uri, account, at| {
        let now = UNIX_EPOCH + Duration::from_secs(at);
        store.cancel_activity(uri, account, now).await.unwrap()
    };
    for (uri, activity) in ["a", "b", "c"].into_iter().zip(&activities) {
        for _ in 0..2 {
            assert!(store.save_activity(uri, activity).await.unwrap());
        }
        assert_eq!(cancel(uri, bob(), 1).await, None);
        // 途中で止まった取り消しを、やり直せる
        for at in [1, 9] {
            assert_eq!(cancel(uri, alice(), at).await.as_ref(), Some(activity));
        }
        assert!(store.is_activity_cancelled(uri, alice()).await.unwrap());
        // 同じ URI でフォローし直すサーバーがある
        let is_follow = matches!(activity, ReceivedActivity::Follow { .. });
        let is_accepted = store.save_activity(uri, activity).await.unwrap();
        assert_eq!(is_accepted, is_follow);
    }
    cancel("a", alice(), 1).await;
    assert_eq!(cancel("d", alice(), 5).await, None);
    assert!(!store.save_activity("d", &activities[2]).await.unwrap());

    let before = UNIX_EPOCH + Duration::from_secs(5);
    store.forget_cancelled_activities(before).await.unwrap();
    assert!(store.save_activity("b", &activities[1]).await.unwrap());
    assert!(!store.save_activity("d", &activities[2]).await.unwrap());
}

async fn repeated_reaction_and_boost_last_until_all_are_cancelled(store: &impl TestStore) {
    insert_remote(store, alice(), "alice").await;
    let (account, post) = (alice(), PostId::from_i64(1));
    let emoji = None;
    let reaction = ReceivedActivity::Reaction {
        account,
        post,
        emoji,
    };
    for activity in [reaction, ReceivedActivity::Boost { account, post }] {
        for uri in ["a", "b"] {
            assert!(store.save_activity(uri, &activity).await.unwrap());
        }
        for (uri, expected) in [("a", None), ("b", Some(&activity))] {
            let cancelled = store.cancel_activity(uri, account, UNIX_EPOCH).await;
            assert_eq!(cancelled.unwrap().as_ref(), expected);
        }
        let later = UNIX_EPOCH + Duration::from_secs(1);
        store.forget_cancelled_activities(later).await.unwrap();
    }
}
