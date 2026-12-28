use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use carabiner_activitypub::{RemoteActor, Signer};
use carabiner_domain::port::Federation;
use carabiner_domain::{
    Account, AccountId, Effects, Event, Follow, FollowState, Post, PostId, RichText, Span,
    SpanKind, Visibility, WebUrl,
};
use carabiner_job_queue::Worker;
use carabiner_store::{PgStore, SqliteStore};

trait TestStore: carabiner_domain::port::Store + carabiner_activitypub::FederationStore {
    fn event_worker(&self, federation: Arc<dyn Federation>) -> Worker<Arc<dyn Federation>>;
}

impl TestStore for SqliteStore {
    fn event_worker(&self, federation: Arc<dyn Federation>) -> Worker<Arc<dyn Federation>> {
        self.event_worker(federation)
    }
}

impl TestStore for PgStore {
    fn event_worker(&self, federation: Arc<dyn Federation>) -> Worker<Arc<dyn Federation>> {
        self.event_worker(federation)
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
    handle_finds_newest_account_ignoring_case,
    every_saved_follow_change_is_announced,
    event_of_unsaved_change_is_not_announced,
    only_posts_related_to_this_instance_are_relevant,
    home_timeline_pages_through_own_and_followed_posts,
    only_accepted_follower_follows_author,
    thread_contains_all_replies_to_oldest_saved_post,
    thread_of_circular_replies_contains_each_post_once,
    actor_keeps_its_id_when_saved_again,
    post_id_belongs_to_one_uri,
    follower_inboxes_prefer_shared_inbox,
    first_signing_key_is_kept_for_each_signer,
    follow_uri_is_replaced_and_outlives_follow,
}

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
        suspended: false,
        origin_url: None,
    }
}

async fn insert_local(store: &impl TestStore, id: AccountId, username: &str) -> bool {
    let user = carabiner_domain::User {
        account_id: id,
        role: carabiner_domain::Role::Member,
        password_hash: "hash".to_owned(),
    };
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
        body: RichText::new("hello".to_owned(), Vec::new()),
        visibility: Visibility::Public,
        in_reply_to: in_reply_to.map(PostId::from_i64),
        mentions: Vec::new(),
        attachments: Vec::new(),
        is_partial: false,
        published_at: UNIX_EPOCH,
        origin_url: None,
    }
}

async fn thread_ids(store: &impl TestStore, id: i64) -> Vec<i64> {
    let thread = store.find_thread(PostId::from_i64(id), None).await.unwrap();
    let mut ids: Vec<_> = thread.iter().map(|view| view.post.id.as_i64()).collect();
    ids.sort_unstable();
    ids
}

fn event(event: Event) -> Effects {
    Effects {
        events: vec![event],
        ..Effects::default()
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
    let last = post(i64::MAX, alice(), None);
    let last_event = Event::PostPublished(last.id);
    store
        .insert_post(&last, event(last_event.clone()))
        .await
        .unwrap();
    let recorder = Arc::new(Recorder::default());
    let last_is_announced = async {
        while !recorder.0.lock().unwrap().contains(&last_event) {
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
    events.retain(|event| *event != last_event);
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

async fn every_saved_follow_change_is_announced(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_remote(store, bob(), "bob").await;
    let pending = follow(1, alice(), bob(), FollowState::Pending);
    let accepted = follow(1, alice(), bob(), FollowState::Accepted);
    let events = [
        Event::FollowRequested(pending),
        Event::FollowCancelled(accepted),
    ];

    let [requested, cancelled] = events.clone().map(event);
    assert!(store.insert_follow(&pending, requested).await.unwrap());
    store.accept_follow(pending.id).await.unwrap();
    let after_accept = store.find_follow(alice(), bob()).await.unwrap();
    store.delete_follow(pending.id, cancelled).await.unwrap();
    let after_delete = store.find_follow_by_id(pending.id).await.unwrap();

    assert_eq!(after_accept, Some(accepted));
    assert_eq!(after_delete, None);
    let announced = announced(store).await;
    assert_eq!(announced.len(), events.len());
    for event in &events {
        let count = |events: &[Event]| events.iter().filter(|e| *e == event).count();
        assert_eq!(count(&announced), count(&events), "{event:?}");
    }
}

async fn event_of_unsaved_change_is_not_announced(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_remote(store, bob(), "bob").await;
    let saved = follow(1, alice(), bob(), FollowState::Pending);
    let duplicate = follow(2, alice(), bob(), FollowState::Pending);
    let saved_post = post(1, alice(), None);
    store
        .insert_follow(&saved, Effects::default())
        .await
        .unwrap();
    store
        .insert_post(&saved_post, Effects::default())
        .await
        .unwrap();

    let follow_was_saved = store
        .insert_follow(&duplicate, event(Event::FollowRequested(duplicate)))
        .await
        .unwrap();
    store.accept_follow(duplicate.id).await.unwrap();
    store
        .delete_follow(duplicate.id, event(Event::FollowCancelled(duplicate)))
        .await
        .unwrap();
    let post_was_saved = store
        .insert_post(&saved_post, event(Event::PostPublished(saved_post.id)))
        .await
        .unwrap();

    assert!(!follow_was_saved);
    assert!(!post_was_saved);
    assert_eq!(announced(store).await, []);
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
        store
            .insert_follow(&follow, Effects::default())
            .await
            .unwrap();
    }
    store
        .insert_post(&post(10, bob(), Some(9)), Effects::default())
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

async fn home_timeline_pages_through_own_and_followed_posts(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    for (id, username) in [(bob(), "bob"), (carol(), "carol"), (dave(), "dave")] {
        insert_remote(store, id, username).await;
    }
    for follow in [
        follow(1, alice(), bob(), FollowState::Accepted),
        follow(2, alice(), carol(), FollowState::Pending),
        follow(3, dave(), alice(), FollowState::Accepted),
    ] {
        store
            .insert_follow(&follow, Effects::default())
            .await
            .unwrap();
    }
    let oldest = post(1, bob(), None);
    let own = post(2, alice(), None);
    let newest = Post {
        body: RichText::new(
            "@alice".to_owned(),
            vec![Span {
                start: 0,
                end: 6,
                kind: SpanKind::Mention(alice()),
            }],
        ),
        visibility: Visibility::Followers,
        mentions: vec![alice()],
        published_at: UNIX_EPOCH + Duration::from_millis(1_234),
        origin_url: WebUrl::parse("https://remote.example/posts/5"),
        ..post(5, bob(), Some(2))
    };
    for post in [
        &oldest,
        &own,
        &post(3, carol(), None),
        &post(4, dave(), None),
        &newest,
    ] {
        store.insert_post(post, Effects::default()).await.unwrap();
    }

    let first = store.home_timeline(alice(), None, 2).await.unwrap();
    let second = store
        .home_timeline(alice(), Some(carabiner_domain::Position::from_i64(2)), 2)
        .await
        .unwrap();

    let first_posts: Vec<_> = first.iter().map(|entry| &entry.view.post).collect();
    let second_posts: Vec<_> = second.iter().map(|entry| &entry.view.post).collect();
    assert_eq!(first_posts, [&newest, &own]);
    assert_eq!(second_posts, [&oldest]);
    assert_eq!(first[0].view.author.id, bob());
    assert_eq!(first[1].view.author.id, alice());
}

async fn only_accepted_follower_follows_author(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    insert_local(store, carol(), "carol").await;
    for follow in [
        follow(1, bob(), alice(), FollowState::Accepted),
        follow(2, carol(), alice(), FollowState::Pending),
    ] {
        store
            .insert_follow(&follow, Effects::default())
            .await
            .unwrap();
    }
    let post = post(1, alice(), None);
    store.insert_post(&post, Effects::default()).await.unwrap();

    for (viewer, expected) in [(Some(bob()), true), (Some(carol()), false), (None, false)] {
        let view = store.find_post(post.id, viewer).await.unwrap().unwrap();
        assert_eq!(view.relation.follows, expected, "{viewer:?}");
    }
}

async fn thread_contains_all_replies_to_oldest_saved_post(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    for (id, in_reply_to) in [
        (1, Some(99)),
        (2, Some(1)),
        (3, Some(2)),
        (4, Some(1)),
        (5, None),
    ] {
        store
            .insert_post(&post(id, alice(), in_reply_to), Effects::default())
            .await
            .unwrap();
    }

    assert_eq!(thread_ids(store, 3).await, [1, 2, 3, 4]);
}

async fn thread_of_circular_replies_contains_each_post_once(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    for (id, in_reply_to) in [(1, 2), (2, 1), (3, 2)] {
        store
            .insert_post(&post(id, alice(), Some(in_reply_to)), Effects::default())
            .await
            .unwrap();
    }

    assert_eq!(thread_ids(store, 3).await, [1, 2, 3]);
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
        .insert_post(&post(1, alice(), None), Effects::default())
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
    let id = store.find_post_id("https://remote.example/a").await;
    assert_eq!(id.unwrap(), Some(PostId::from_i64(2)));
    let uri = store.find_post_uri(PostId::from_i64(2)).await.unwrap();
    assert_eq!(uri.as_deref(), Some("https://remote.example/a"));
}

async fn follower_inboxes_prefer_shared_inbox(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_local(store, bob(), "bob").await;
    let shared = "https://shared.example/inbox";
    for (id, uri, shared_inbox, state) in [
        (
            3,
            "https://shared.example/3",
            Some(shared),
            FollowState::Accepted,
        ),
        (
            4,
            "https://shared.example/4",
            Some(shared),
            FollowState::Accepted,
        ),
        (5, "https://single.example/5", None, FollowState::Accepted),
        (6, "https://pending.example/6", None, FollowState::Pending),
    ] {
        let id = AccountId::from_i64(id);
        let actor = RemoteActor {
            shared_inbox: shared_inbox.map(str::to_owned),
            ..actor(uri)
        };
        store
            .save_actor(&account(id, "remote", Some("remote.example")), &actor)
            .await
            .unwrap();
        store
            .insert_follow(&follow(id.as_i64(), id, alice(), state), Effects::default())
            .await
            .unwrap();
    }
    store
        .insert_follow(
            &follow(1, bob(), alice(), FollowState::Accepted),
            Effects::default(),
        )
        .await
        .unwrap();

    let mut inboxes = store.follower_inboxes(alice()).await.unwrap();

    inboxes.sort_unstable();
    assert_eq!(inboxes, [shared, "https://single.example/5/inbox"]);
}

async fn first_signing_key_is_kept_for_each_signer(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;

    for (signer, key) in [(Signer::Instance, 1), (Signer::Account(alice()), 2)] {
        assert_eq!(store.find_signing_key(signer).await.unwrap(), None);
        for new_key in [key, key + 10] {
            let saved = store.save_signing_key(signer, vec![new_key]).await.unwrap();
            assert_eq!(saved, [key]);
        }
    }
}

async fn follow_uri_is_replaced_and_outlives_follow(store: &impl TestStore) {
    insert_local(store, alice(), "alice").await;
    insert_remote(store, bob(), "bob").await;
    let follow = follow(1, bob(), alice(), FollowState::Pending);
    store
        .insert_follow(&follow, Effects::default())
        .await
        .unwrap();

    for uri in ["https://remote.example/old", "https://remote.example/new"] {
        store.save_follow_uri(bob(), alice(), uri).await.unwrap();
    }
    store
        .delete_follow(follow.id, Effects::default())
        .await
        .unwrap();

    let uri = store.find_follow_uri(bob(), alice()).await.unwrap();
    assert_eq!(uri.as_deref(), Some("https://remote.example/new"));
}
