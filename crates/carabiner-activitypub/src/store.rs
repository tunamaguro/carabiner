use carabiner_domain::{AccountId, Failure, PostId};

use crate::BoxFuture;

/// 連合のプロトコルに固有の情報の保存先
///
/// 一つの呼び出しの中の変更は、すべて保存するか何も保存しないかのどちらかにする。
pub trait FederationStore: Send + Sync {
    fn find_signing_key(&self, signer: Signer) -> BoxFuture<'_, Result<Option<Vec<u8>>, Failure>>;

    /// 鍵がまだなければ `key` を保存する。保存されている鍵を返す。
    fn save_signing_key(
        &self,
        signer: Signer,
        key: Vec<u8>,
    ) -> BoxFuture<'_, Result<Vec<u8>, Failure>>;

    /// 他のサーバーのアカウントと、そのアクターの情報を一緒に保存し、アカウントの ID を返す
    ///
    /// 同じ URI のアクターを知っていれば、ID を変えずに内容を置き換え、その ID を返す。`account.id` は使わない。
    /// 削除済みのアカウントなら、内容を置き換えずに ID だけを返す。
    fn save_actor<'a>(
        &'a self,
        account: &'a carabiner_domain::Account,
        actor: &'a RemoteActor,
    ) -> BoxFuture<'a, Result<AccountId, Failure>>;

    fn find_actor(&self, id: AccountId) -> BoxFuture<'_, Result<Option<RemoteActor>, Failure>>;

    fn find_account_id<'a>(
        &'a self,
        actor_uri: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountId>, Failure>>;

    /// 鍵の ID から、その鍵を公開しているアカウントを探す
    fn find_account_id_by_key<'a>(
        &'a self,
        key_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountId>, Failure>>;

    /// 他のサーバーの投稿の URI に対応する ID を返す。なければ `None` を返す。
    ///
    /// ID が返っても、投稿が保存されているとは限らない。
    fn find_post_id<'a>(&'a self, uri: &'a str) -> BoxFuture<'a, Result<Option<PostId>, Failure>>;

    /// 他のサーバーの投稿の URI に対応する ID を返す。まだなければ `candidate` を対応する ID にする。
    ///
    /// ID が返っても、投稿が保存されているとは限らない。`candidate` をほかの投稿が使っていれば `None` を返す。
    fn reserve_post_id<'a>(
        &'a self,
        uri: &'a str,
        candidate: PostId,
    ) -> BoxFuture<'a, Result<Option<PostId>, Failure>>;

    /// 他のサーバーの投稿の URI
    fn find_post_uri(&self, id: PostId) -> BoxFuture<'_, Result<Option<String>, Failure>>;

    /// `account` のフォロワーがいる他のサーバーの inbox を、重複なく返す
    ///
    /// 共有の inbox を公開しているアカウントには、共有の inbox を使う。承認待ちは含まない。
    fn follower_inboxes(&self, account: AccountId) -> BoxFuture<'_, Result<Vec<String>, Failure>>;

    /// 他のサーバーから届いたフォローの申請の URI を覚える。申請し直されたら新しい URI に置き換える。
    fn save_follow_uri<'a>(
        &'a self,
        follower: AccountId,
        followee: AccountId,
        uri: &'a str,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    fn find_follow_uri(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> BoxFuture<'_, Result<Option<String>, Failure>>;

    /// `account` を知っていて、その削除を伝えるべき inbox を、重複なく返す
    ///
    /// 次のアカウントの inbox である。
    ///
    /// - `account` をフォローしているか、`account` がフォローしている。承認待ちを含む。
    /// - `account` の投稿でメンションされたか、その投稿に返信、リアクション、ブーストをした。
    /// - `account` がリアクションかブーストをした投稿の投稿者である。
    fn related_inboxes(&self, account: AccountId) -> BoxFuture<'_, Result<Vec<String>, Failure>>;

    /// 取り消せるアクティビティの URI を、それがしたことと一緒に覚える
    ///
    /// URI は、アクティビティをしたアカウントごとに区別する。
    /// 同じ URI を覚えていれば、内容は変えない。すでに取り消された URI なら `false` を返す。
    ///
    /// ただし、一度届いて取り消されたフォローが同じ URI でもう一度届いたら、取り消されていないことにして `true` を返す。
    /// フォローし直すときに、前と同じ URI を使うサーバーがある。
    fn save_activity<'a>(
        &'a self,
        uri: &'a str,
        activity: &'a ReceivedActivity,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// `account` の、URI のアクティビティを取り消し済みにし、それがしたことを返す
    ///
    /// すでに取り消し済みでも同じものを返すので、途中で止まった取り消しをやり直せる。
    /// リアクションとブーストは、同じことをした別のアクティビティが取り消されずに残っていれば、`None` を返す。
    ///
    /// まだ届いていなければ `None` を返し、あとから届いても [`save_activity`](Self::save_activity) が
    /// `false` を返すようにする。
    fn cancel_activity<'a>(
        &'a self,
        uri: &'a str,
        account: AccountId,
        now: std::time::SystemTime,
    ) -> BoxFuture<'a, Result<Option<ReceivedActivity>, Failure>>;

    /// `account` の、URI のアクティビティが取り消し済みか。届いていなければ `false` を返す。
    fn is_activity_cancelled<'a>(
        &'a self,
        uri: &'a str,
        account: AccountId,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// `cancelled_before` より前に取り消し済みにしたアクティビティを忘れる
    fn forget_cancelled_activities(
        &self,
        cancelled_before: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<(), Failure>>;
}

/// 署名に使う鍵の持ち主
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signer {
    /// このサーバー自身。特定の利用者の操作によらない取得に使う。
    Instance,
    Account(AccountId),
}

/// 他のサーバーのアクターのうち、連合のプロトコルに使う情報
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteActor {
    pub uri: String,
    pub inbox: String,
    pub shared_inbox: Option<String>,
    /// フォロワーの一覧の URI。フォロワー限定の投稿の宛先になる。
    pub followers: Option<String>,
    pub key_id: String,
    /// SubjectPublicKeyInfo の DER
    pub public_key: Vec<u8>,
    pub fetched_at: std::time::SystemTime,
}

/// 他のサーバーのアカウントがした、あとで取り消せること
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceivedActivity {
    Follow {
        follower: AccountId,
        followee: AccountId,
    },
    Reaction {
        account: AccountId,
        post: PostId,
        /// `None` は、いいねを表す
        emoji: Option<carabiner_domain::Emoji>,
    },
    Boost {
        account: AccountId,
        post: PostId,
    },
}
