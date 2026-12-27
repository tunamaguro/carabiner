use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use carabiner_activitypub::{FederationStore, RemoteActor, Signer};
use carabiner_domain::{
    Account, AccountId, Event, Failure, Follow, FollowId, FollowState, Handle, Post, PostId,
    PostView, Role, User, port,
};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// ポートの説明のとおりに動く、メモリ上の保存先
#[derive(Default)]
pub struct FakeStore(Mutex<State>);

#[derive(Default)]
struct State {
    accounts: HashMap<AccountId, Account>,
    follows: Vec<Follow>,
    posts: HashMap<PostId, Post>,
    events: Vec<Event>,
    signing_keys: Vec<(Signer, Vec<u8>)>,
    actors: HashMap<AccountId, RemoteActor>,
    post_uris: HashMap<String, PostId>,
    follow_uris: HashMap<(AccountId, AccountId), String>,
}

impl FakeStore {
    pub fn add_account(&self, account: Account) {
        self.lock().accounts.insert(account.id, account);
    }

    pub fn take_events(&self) -> Vec<Event> {
        std::mem::take(&mut self.lock().events)
    }

    pub fn posts(&self) -> Vec<Post> {
        self.lock().posts.values().cloned().collect()
    }

    pub fn follows(&self) -> Vec<Follow> {
        self.lock().follows.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0
            .lock()
            .expect("no test panics while holding the lock")
    }
}

impl State {
    fn is_follower(&self, follower: AccountId, followee: AccountId) -> bool {
        self.follows.iter().any(|follow| {
            follow.follower == follower
                && follow.followee == followee
                && follow.state == FollowState::Accepted
        })
    }
}

fn ready<'a, T: Send + 'a>(value: T) -> BoxFuture<'a, Result<T, Failure>> {
    Box::pin(std::future::ready(Ok(value)))
}

impl port::Accounts for FakeStore {
    fn insert_user<'a>(
        &'a self,
        _: &'a Account,
        _: &'a User,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        unimplemented!("federation does not add users")
    }

    fn set_role(&self, _: AccountId, _: Role) -> BoxFuture<'_, Result<(), Failure>> {
        unimplemented!("federation does not change roles")
    }

    fn set_password_hash<'a>(
        &'a self,
        _: AccountId,
        _: &'a str,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        unimplemented!("federation does not change passwords")
    }

    fn find_account(&self, id: AccountId) -> BoxFuture<'_, Result<Option<Account>, Failure>> {
        ready(self.lock().accounts.get(&id).cloned())
    }

    fn find_account_by_handle<'a>(
        &'a self,
        handle: &'a Handle,
    ) -> BoxFuture<'a, Result<Option<Account>, Failure>> {
        let state = self.lock();
        let found = state.accounts.values().filter(|account| {
            account.handle.host == handle.host
                && account
                    .handle
                    .username
                    .eq_ignore_ascii_case(&handle.username)
        });
        ready(found.max_by_key(|account| account.id).cloned())
    }
}

impl port::Follows for FakeStore {
    fn find_follow(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> BoxFuture<'_, Result<Option<Follow>, Failure>> {
        let state = self.lock();
        let mut follows = state.follows.iter();
        ready(
            follows
                .find(|follow| follow.follower == follower && follow.followee == followee)
                .copied(),
        )
    }

    fn find_follow_by_id(&self, id: FollowId) -> BoxFuture<'_, Result<Option<Follow>, Failure>> {
        let state = self.lock();
        ready(state.follows.iter().find(|follow| follow.id == id).copied())
    }

    fn insert_follow<'a>(
        &'a self,
        follow: &'a Follow,
        event: Option<Event>,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let mut state = self.lock();
        let is_new = !state
            .follows
            .iter()
            .any(|known| known.follower == follow.follower && known.followee == follow.followee);
        if is_new {
            state.follows.push(*follow);
            state.events.extend(event);
        }
        ready(is_new)
    }

    fn accept_follow(
        &self,
        id: FollowId,
        event: Option<Event>,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        let mut state = self.lock();
        if let Some(follow) = state.follows.iter_mut().find(|follow| follow.id == id) {
            follow.state = FollowState::Accepted;
            state.events.extend(event);
        }
        ready(())
    }

    fn delete_follow(
        &self,
        id: FollowId,
        event: Option<Event>,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        let mut state = self.lock();
        if let Some(at) = state.follows.iter().position(|follow| follow.id == id) {
            state.follows.remove(at);
            state.events.extend(event);
        }
        ready(())
    }
}

impl port::Posts for FakeStore {
    fn insert_post<'a>(
        &'a self,
        post: &'a Post,
        event: Option<Event>,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let mut state = self.lock();
        let is_new = !state.posts.contains_key(&post.id);
        if is_new {
            state.posts.insert(post.id, post.clone());
            state.events.extend(event);
        }
        ready(is_new)
    }

    fn is_relevant<'a>(&'a self, post: &'a Post) -> BoxFuture<'a, Result<bool, Failure>> {
        let state = self.lock();
        let is_local = |id: &AccountId| state.accounts.get(id).is_some_and(Account::is_local);
        let has_local_follower = state
            .accounts
            .keys()
            .any(|id| is_local(id) && state.is_follower(*id, post.author));
        let is_reply = post
            .in_reply_to
            .is_some_and(|parent| state.posts.contains_key(&parent));
        let has_reply = state
            .posts
            .values()
            .any(|reply| reply.in_reply_to == Some(post.id));
        ready(has_local_follower || post.mentions.iter().any(is_local) || is_reply || has_reply)
    }

    fn find_post(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Option<PostView>, Failure>> {
        let state = self.lock();
        ready(state.posts.get(&id).map(|post| PostView {
            post: post.clone(),
            author: state.accounts[&post.author].clone(),
            viewer_follows_author:
                viewer.is_some_and(|viewer| state.is_follower(viewer, post.author)),
        }))
    }

    fn find_thread(
        &self,
        _: PostId,
        _: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Vec<PostView>, Failure>> {
        unimplemented!("federation does not read threads")
    }

    fn home_timeline(
        &self,
        _: AccountId,
        _: Option<PostId>,
        _: u32,
    ) -> BoxFuture<'_, Result<Vec<PostView>, Failure>> {
        unimplemented!("federation does not read timelines")
    }
}

impl FederationStore for FakeStore {
    fn find_signing_key(&self, signer: Signer) -> BoxFuture<'_, Result<Option<Vec<u8>>, Failure>> {
        let state = self.lock();
        let found = state
            .signing_keys
            .iter()
            .find(|(owner, _)| *owner == signer);
        ready(found.map(|(_, key)| key.clone()))
    }

    fn save_signing_key(
        &self,
        signer: Signer,
        key: Vec<u8>,
    ) -> BoxFuture<'_, Result<Vec<u8>, Failure>> {
        let mut state = self.lock();
        let found = state
            .signing_keys
            .iter()
            .find(|(owner, _)| *owner == signer);
        let saved = found.map(|(_, key)| key.clone());
        ready(saved.unwrap_or_else(|| {
            state.signing_keys.push((signer, key.clone()));
            key
        }))
    }

    fn save_actor<'a>(
        &'a self,
        account: &'a Account,
        actor: &'a RemoteActor,
    ) -> BoxFuture<'a, Result<AccountId, Failure>> {
        let mut state = self.lock();
        let known = state
            .actors
            .iter()
            .find(|(_, known)| known.uri == actor.uri);
        let id = known.map_or(account.id, |(id, _)| *id);
        state.actors.insert(id, actor.clone());
        state.accounts.insert(
            id,
            Account {
                id,
                ..account.clone()
            },
        );
        ready(id)
    }

    fn find_actor(&self, id: AccountId) -> BoxFuture<'_, Result<Option<RemoteActor>, Failure>> {
        ready(self.lock().actors.get(&id).cloned())
    }

    fn find_account_id<'a>(
        &'a self,
        actor_uri: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountId>, Failure>> {
        let state = self.lock();
        let found = state
            .actors
            .iter()
            .find(|(_, actor)| actor.uri == actor_uri);
        ready(found.map(|(id, _)| *id))
    }

    fn find_account_id_by_key<'a>(
        &'a self,
        key_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountId>, Failure>> {
        let state = self.lock();
        let found = state
            .actors
            .iter()
            .find(|(_, actor)| actor.key_id == key_id);
        ready(found.map(|(id, _)| *id))
    }

    fn find_post_id<'a>(&'a self, uri: &'a str) -> BoxFuture<'a, Result<Option<PostId>, Failure>> {
        ready(self.lock().post_uris.get(uri).copied())
    }

    fn reserve_post_id<'a>(
        &'a self,
        uri: &'a str,
        candidate: PostId,
    ) -> BoxFuture<'a, Result<Option<PostId>, Failure>> {
        let mut state = self.lock();
        let is_taken = state.posts.contains_key(&candidate)
            || state.post_uris.values().any(|id| *id == candidate);
        let known = state.post_uris.get(uri).copied();
        let reserved = known.or((!is_taken).then_some(candidate));
        if let Some(id) = reserved {
            state.post_uris.insert(uri.to_owned(), id);
        }
        ready(reserved)
    }

    fn find_post_uri(&self, id: PostId) -> BoxFuture<'_, Result<Option<String>, Failure>> {
        let state = self.lock();
        let found = state.post_uris.iter().find(|(_, known)| **known == id);
        ready(found.map(|(uri, _)| uri.clone()))
    }

    fn follower_inboxes(&self, account: AccountId) -> BoxFuture<'_, Result<Vec<String>, Failure>> {
        let state = self.lock();
        let followers = state
            .actors
            .iter()
            .filter(|(id, _)| state.is_follower(**id, account));
        let inboxes: BTreeSet<String> = followers
            .map(|(_, actor)| actor.shared_inbox.as_ref().unwrap_or(&actor.inbox).clone())
            .collect();
        ready(inboxes.into_iter().collect())
    }

    fn save_follow_uri<'a>(
        &'a self,
        follower: AccountId,
        followee: AccountId,
        uri: &'a str,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        let mut state = self.lock();
        state
            .follow_uris
            .insert((follower, followee), uri.to_owned());
        ready(())
    }

    fn find_follow_uri(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> BoxFuture<'_, Result<Option<String>, Failure>> {
        ready(self.lock().follow_uris.get(&(follower, followee)).cloned())
    }
}
