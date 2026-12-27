//! 外側から実装して渡す、外部の仕組みへの入り口
//!
//! 保存の操作は、一つの呼び出しの中の変更を、すべて保存するか何も保存しないかのどちらかにする。
//! `event` を受け取る操作は、変更と出来事を一緒に保存する。

use crate::{Account, AccountId, BoxFuture, Event, Failure, Follow, Post, PostId, PostView};

/// 保存先
pub trait Store: Accounts + Follows + Posts {}

impl<T: Accounts + Follows + Posts> Store for T {}

pub trait Accounts: Send + Sync {
    /// 利用者とそのアカウントを加える。ユーザー名が使用中なら、何もせずに `false` を返す。
    fn insert_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a crate::User,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    fn set_role(&self, id: AccountId, role: crate::Role) -> BoxFuture<'_, Result<(), Failure>>;

    fn set_password_hash<'a>(
        &'a self,
        id: AccountId,
        hash: &'a str,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    fn find_account(&self, id: AccountId) -> BoxFuture<'_, Result<Option<Account>, Failure>>;

    /// ユーザー名とホストの大文字と小文字は区別しない
    ///
    /// 他のサーバーが同じハンドルで別のアカウントを作り直したときは、最も大きい ID のアカウントを返す。
    fn find_account_by_handle<'a>(
        &'a self,
        handle: &'a crate::Handle,
    ) -> BoxFuture<'a, Result<Option<Account>, Failure>>;
}

pub trait Follows: Send + Sync {
    fn find_follow(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> BoxFuture<'_, Result<Option<Follow>, Failure>>;

    fn find_follow_by_id(
        &self,
        id: crate::FollowId,
    ) -> BoxFuture<'_, Result<Option<Follow>, Failure>>;

    /// 同じ `follower` と `followee` のフォローがすでにあれば、`event` も保存せずに `false` を返す
    fn insert_follow<'a>(
        &'a self,
        follow: &'a Follow,
        event: Option<Event>,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// フォローを承認済みにする。すでに承認済みでも `event` を保存する。フォローがなければ何もしない。
    fn accept_follow(
        &self,
        id: crate::FollowId,
        event: Option<Event>,
    ) -> BoxFuture<'_, Result<(), Failure>>;

    /// フォローがなければ、`event` も保存しない
    fn delete_follow(
        &self,
        id: crate::FollowId,
        event: Option<Event>,
    ) -> BoxFuture<'_, Result<(), Failure>>;
}

pub trait Posts: Send + Sync {
    /// 投稿を加える。返信先の投稿は、保存されていなくてもよい。
    ///
    /// 同じ ID の投稿があれば、`event` も保存せずに `false` を返す。
    fn insert_post<'a>(
        &'a self,
        post: &'a Post,
        event: Option<Event>,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// まだ保存していない `post` が、このインスタンスの誰かに関わるか
    ///
    /// 次のどれかなら関わる。
    ///
    /// - 投稿者に、このインスタンスのフォロワーがいる。承認待ちは含まない。
    /// - このインスタンスのアカウントにメンションしている。
    /// - 返信先の投稿が保存されている。
    /// - 保存されている投稿が、`post` に返信している。
    fn is_relevant<'a>(&'a self, post: &'a Post) -> BoxFuture<'a, Result<bool, Failure>>;

    /// 公開範囲によらず返す。見せてよいかは呼び出す側が決める。
    fn find_post(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Option<PostView>, Failure>>;

    /// `id` の投稿の返信元を、保存されている限りさかのぼり、その最も古い投稿から始まる返信をすべて返す
    ///
    /// 順序は決めない。公開範囲によらず返し、見せてよいかは呼び出す側が決める。
    /// 他のサーバーの投稿は、互いに返信し合って循環していることがある。同じ投稿は一度だけ返す。
    fn find_thread(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Vec<PostView>, Failure>>;

    /// `viewer` 自身と、`viewer` がフォローしているアカウントの投稿を、ID の大きい順に返す
    ///
    /// 承認待ちのフォローは含まない。
    fn home_timeline(
        &self,
        viewer: AccountId,
        before: Option<PostId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<PostView>, Failure>>;
}

/// 他のサーバーのアカウントを探す
pub trait Directory: Send + Sync {
    /// 見つけたアカウントを、保存してから返す
    ///
    /// URL がこのインスタンスのアカウントを指すこともある。
    fn find<'a>(
        &'a self,
        query: &'a crate::AccountQuery,
    ) -> BoxFuture<'a, Result<Option<Account>, Failure>>;
}

/// 出来事を他のサーバーに伝える
pub trait Federation: Send + Sync {
    /// 同じ出来事を二度以上渡すことがあり、出来事が起きた順に渡すとも限らない
    fn announce(&self, event: Event) -> BoxFuture<'_, Result<(), Failure>>;
}

pub trait PasswordHasher: Send + Sync {
    /// 元のパスワードを推測できない文字列にする
    fn hash(&self, password: String) -> BoxFuture<'_, Result<String, Failure>>;
}

pub trait Clock: Send + Sync {
    fn now(&self) -> std::time::SystemTime;
}

pub trait Random: Send + Sync {
    /// 推測できない乱数で `buf` を埋める
    fn fill(&self, buf: &mut [u8]);
}
