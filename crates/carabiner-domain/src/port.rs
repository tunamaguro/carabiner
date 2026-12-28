//! 外側から実装して渡す、外部の仕組みへの入り口
//!
//! 保存の操作は、一つの呼び出しの中の変更を、すべて保存するか何も保存しないかのどちらかにする。
//! [`Effects`] を受け取る操作は、変更と一緒に出来事、通知、メールを保存する。変更しなかったときは、どれも保存しない。
//! 通知のうち、宛先がこのインスタンスの利用者でないものと、宛先と `actor` が同じものは保存しない。

use crate::{
    Account, AccountId, BoxFuture, Effects, Event, Failure, Follow, Host, MediaKey, Position, Post,
    PostId, Token,
};

/// 保存先
pub trait Store:
    Accounts
    + Users
    + Applications
    + Follows
    + Posts
    + Reactions
    + Boosts
    + Bookmarks
    + Notifications
    + Restrictions
    + MediaRecords
    + Administration
{
}

impl<T> Store for T where
    T: Accounts
        + Users
        + Applications
        + Follows
        + Posts
        + Reactions
        + Boosts
        + Bookmarks
        + Notifications
        + Restrictions
        + MediaRecords
        + Administration
{
}

/// 削除したアカウントは、どの操作でも返さない。凍結したアカウントは返す。
pub trait Accounts: Send + Sync {
    fn find_account(&self, id: AccountId) -> BoxFuture<'_, Result<Option<Account>, Failure>>;

    /// ユーザー名とホストの大文字と小文字は区別しない
    ///
    /// 他のサーバーが同じハンドルで別のアカウントを作り直したときは、最も大きい ID のアカウントを返す。
    fn find_account_by_handle<'a>(
        &'a self,
        handle: &'a crate::Handle,
    ) -> BoxFuture<'a, Result<Option<Account>, Failure>>;

    /// フォローの数に、承認待ちは含まない
    fn view_account(
        &self,
        id: AccountId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Option<crate::AccountView>, Failure>>;

    /// 表示名、自己紹介、アイコン、承認の要否、ログインしていない人に見せる範囲だけを `account` の内容に置き換える
    fn update_profile<'a>(
        &'a self,
        account: &'a Account,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    /// アカウントを削除済みにする。利用者なら、ログインに使う情報と、使われていない招待も消す。
    ///
    /// ユーザー名は残し、あとの登録で使えないようにする。すでに削除済みなら何もしない。
    fn mark_account_deleted(
        &self,
        id: AccountId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>>;

    /// アカウントの投稿、フォロー、リアクション、ブースト、ブックマーク、通知、制限を消し、プロフィールを空にする
    ///
    /// アップロードしたファイルの記録は、[`MediaRecords::unused_media`] が返すように残す。二度呼んでもよい。
    fn purge_account(&self, id: AccountId) -> BoxFuture<'_, Result<(), Failure>>;
}

/// 利用者と、そのログインと招待
///
/// トークンは、保存した内容が漏れても使えないように、元に戻せない形に変えて保存する。
pub trait Users: Send + Sync {
    /// ユーザー名が使用中か、削除したアカウントのものか
    fn is_username_used<'a>(
        &'a self,
        username: &'a crate::Username,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// 利用者とそのアカウントを加える。[使えないユーザー名](Self::is_username_used)なら、何もせずに `false` を返す。
    fn insert_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a crate::User,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// [`insert_user`](Self::insert_user) と同時に、招待を使用済みにする
    ///
    /// ユーザー名を使えないか、招待がないか使用済みなら、何もせずに `false` を返す。
    fn insert_invited_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a crate::User,
        invite: &'a Token,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// 凍結した利用者も返す
    fn find_user(&self, id: AccountId) -> BoxFuture<'_, Result<Option<crate::User>, Failure>>;

    fn set_role(&self, id: AccountId, role: crate::Role) -> BoxFuture<'_, Result<(), Failure>>;

    /// パスワードを受け取った時刻を `now` にし、間違えた回数を 1 増やす
    ///
    /// 間違えた回数が `failed_logins` から変わっていれば、何もせずに `false` を返す。
    fn count_failed_login(
        &self,
        id: AccountId,
        failed_logins: u32,
        now: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<bool, Failure>>;

    /// 間違えた回数を 0 に戻す
    fn clear_failed_logins(&self, id: AccountId) -> BoxFuture<'_, Result<(), Failure>>;

    /// ハッシュを置き換え、間違えた回数を 0 に戻し、利用者のログインをすべて消す
    fn set_password_hash<'a>(
        &'a self,
        id: AccountId,
        hash: &'a str,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    /// ログインを加える
    ///
    /// 利用者のハッシュが `password_hash` から変わっているか、利用者が凍結されていれば、何もせずに `false` を返す。
    fn insert_session<'a>(
        &'a self,
        token: &'a Token,
        session: &'a crate::Session,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// ログインの期限を置き換える。ログインがなければ何もしない。
    fn extend_session<'a>(
        &'a self,
        token: &'a Token,
        expires_at: std::time::SystemTime,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    fn find_session<'a>(
        &'a self,
        token: &'a Token,
    ) -> BoxFuture<'a, Result<Option<crate::Session>, Failure>>;

    fn delete_session<'a>(&'a self, token: &'a Token) -> BoxFuture<'a, Result<(), Failure>>;

    fn insert_invite<'a>(&'a self, invite: &'a crate::Invite)
    -> BoxFuture<'a, Result<(), Failure>>;

    /// 使用済みの招待は返さない
    fn find_invite<'a>(
        &'a self,
        token: &'a Token,
    ) -> BoxFuture<'a, Result<Option<crate::Invite>, Failure>>;

    /// `now` までに期限が過ぎたログインと招待を消す
    fn delete_expired(&self, now: std::time::SystemTime) -> BoxFuture<'_, Result<(), Failure>>;
}

/// 登録の申請
pub trait Applications: Send + Sync {
    /// 申請を、まだメールアドレスを確かめていないものとして加える
    ///
    /// 同じメールアドレスの申請があれば、何もせずに `false` を返す。`token` は、元に戻せない形に変えて保存する。
    fn insert_application<'a>(
        &'a self,
        application: &'a crate::Application,
        token: &'a Token,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// メールアドレスを確かめた申請も返す
    fn find_application_by_token<'a>(
        &'a self,
        token: &'a Token,
    ) -> BoxFuture<'a, Result<Option<crate::Application>, Failure>>;

    /// メールアドレスを確かめたことにする
    fn confirm_application(&self, id: crate::ApplicationId) -> BoxFuture<'_, Result<(), Failure>>;

    /// メールアドレスを確かめた申請を、ID の小さい順に返す
    fn list_applications(&self) -> BoxFuture<'_, Result<Vec<crate::Application>, Failure>>;

    /// 申請を消して、利用者とそのアカウントを加える
    ///
    /// [使えないユーザー名](Users::is_username_used)か、申請がなければ、何もせずに `false` を返す。
    fn insert_applied_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a crate::User,
        application: crate::ApplicationId,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// 申請を消す。なければ何もしない。
    fn delete_application(
        &self,
        id: crate::ApplicationId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>>;

    /// `applied_before` より前に申請して、まだメールアドレスを確かめていない申請を消す
    fn delete_unconfirmed_applications(
        &self,
        applied_before: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<(), Failure>>;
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

    /// `account` と `target` の間のフォローを、承認待ちも含めて両方の向きで返す
    fn find_follows_between<'a>(
        &'a self,
        account: AccountId,
        target: &'a crate::RestrictionTarget,
    ) -> BoxFuture<'a, Result<Vec<Follow>, Failure>>;

    /// このインスタンスの利用者が、`account` をフォローしているか。承認待ちは含まない。
    fn has_local_followers(&self, account: AccountId) -> BoxFuture<'_, Result<bool, Failure>>;

    /// 同じ `follower` と `followee` のフォローがすでにあるか、どちらかが削除済みなら、何もせずに `false` を返す
    fn insert_follow<'a>(
        &'a self,
        follow: &'a Follow,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// フォローを承認済みにする。承認待ちのフォローがなければ何もしない。
    fn accept_follow(
        &self,
        id: crate::FollowId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>>;

    /// `account` への承認待ちのフォローを、ID の小さい順に返す。凍結か削除したアカウントからのものは含まない。
    fn list_follow_requests(
        &self,
        account: AccountId,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<crate::FollowEntry>, Failure>>;

    /// `account` のフォロワーを、フォローの ID の大きい順に返す
    ///
    /// 承認待ちと、凍結か削除したアカウントと、連合を遮断したホストのアカウントは含まない。
    fn list_followers(
        &self,
        account: AccountId,
        before: Option<crate::FollowId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<crate::FollowEntry>, Failure>>;

    /// `account` がフォローしているアカウントを、フォローの ID の大きい順に返す
    ///
    /// 含まないものは、[`list_followers`](Self::list_followers) と同じである。
    fn list_following(
        &self,
        account: AccountId,
        before: Option<crate::FollowId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<crate::FollowEntry>, Failure>>;

    /// フォローと、その通知を消す。フォローがなければ何もしない。
    fn delete_follow(
        &self,
        id: crate::FollowId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>>;

    /// 保存する変更のない出来事を保存する
    fn save_event(&self, event: Event) -> BoxFuture<'_, Result<(), Failure>>;
}

/// 凍結か削除したアカウントと、連合を遮断したホストのアカウントの投稿とブーストは、どの操作でも返さない
pub trait Posts: Send + Sync {
    /// 投稿を加える。返信先の投稿は、保存されていなくてもよい。
    ///
    /// 同じ ID の投稿があるか、[`delete_received_post`](Self::delete_received_post) で消した ID か、
    /// 投稿者が削除済みなら、何もせずに `false` を返す。
    fn insert_post<'a>(
        &'a self,
        post: &'a Post,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// 注意書き、本文、メンション、添付、[`Post::is_partial`]、編集した時刻だけを `post` の内容に置き換える
    ///
    /// 投稿がないか、保存されている編集の時刻が `post` と同じかそれより新しければ、何もしない。
    fn update_post<'a>(
        &'a self,
        post: &'a Post,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    /// 投稿と、それに付いたリアクション、ブースト、ブックマーク、通知を消す。投稿がなければ何もしない。
    fn delete_post(&self, id: PostId, effects: Effects) -> BoxFuture<'_, Result<(), Failure>>;

    /// 他のサーバーの `author` の投稿を、付いたものと一緒に消し、消した ID を覚える
    ///
    /// 投稿がまだ届いていなくても ID を覚える。連合を遮断したホストの投稿も消す。別の投稿者の投稿なら何もしない。
    fn delete_received_post(
        &self,
        id: PostId,
        author: AccountId,
    ) -> BoxFuture<'_, Result<(), Failure>>;

    /// 投稿でメンションされたか、投稿に返信、リアクション、ブーストをしたアカウントを、重複なく返す
    fn involved_accounts(&self, id: PostId) -> BoxFuture<'_, Result<Vec<AccountId>, Failure>>;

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
    ) -> BoxFuture<'_, Result<Option<crate::PostView>, Failure>>;

    /// `id` の投稿と、保存されている限りさかのぼった返信元と、`id` から続く返信を、`limit` 件まで返す
    ///
    /// 多すぎるときは、`id` に近いものから選ぶ。`id` の投稿と返信元は、合わせて `limit` の半分までにする。
    /// 返す順序は決めない。
    /// 公開範囲によらず返し、見せてよいかは呼び出す側が決める。
    /// 他のサーバーの投稿は、互いに返信し合って循環していることがある。同じ投稿は一度だけ返す。
    fn find_thread(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<crate::Thread, Failure>>;

    /// `viewer` 自身の投稿と、`viewer` がフォローしているアカウントの投稿とブーストを、位置の大きい順に返す
    ///
    /// `viewer` 自身のブーストと、承認待ちのフォローは含まない。投稿者かブーストした人を `viewer` がブロックかミュートしている項目は含まない。
    /// [`PostView::is_visible_to`](crate::PostView::is_visible_to) が成り立たない投稿も含まない。
    /// 同じ投稿を複数の人がブーストしていれば、それぞれを項目として返す。
    fn home_timeline(
        &self,
        viewer: AccountId,
        before: Option<Position>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<crate::TimelineEntry>, Failure>>;

    /// このインスタンスのアカウントの、公開範囲が [`Public`](crate::Visibility::Public) の投稿を、位置の大きい順に返す
    ///
    /// 投稿者を `viewer` がブロックかミュートしている投稿と、
    /// [`PostView::is_visible_to`](crate::PostView::is_visible_to) が成り立たない投稿は含まない。
    fn local_timeline(
        &self,
        viewer: AccountId,
        before: Option<Position>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<crate::TimelineEntry>, Failure>>;

    /// `account` の投稿とブーストを、位置の大きい順に返す
    ///
    /// [`PostView::is_visible_to`](crate::PostView::is_visible_to) が成り立たない投稿は含まない。
    fn account_timeline(
        &self,
        account: AccountId,
        viewer: Option<AccountId>,
        before: Option<Position>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<crate::TimelineEntry>, Failure>>;
}

pub trait Reactions: Send + Sync {
    fn find_reaction<'a>(
        &'a self,
        account: AccountId,
        post: PostId,
        emoji: Option<&'a crate::Emoji>,
    ) -> BoxFuture<'a, Result<Option<crate::Reaction>, Failure>>;

    /// 同じアカウントが同じ投稿に同じリアクションを付けているか、投稿がないか、アカウントが削除済みなら何もしない
    fn insert_reaction<'a>(
        &'a self,
        reaction: &'a crate::Reaction,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    /// リアクションと、その通知を消す。リアクションがなければ何もしない。
    fn delete_reaction(
        &self,
        id: crate::ReactionId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>>;
}

pub trait Boosts: Send + Sync {
    fn find_boost(
        &self,
        account: AccountId,
        post: PostId,
    ) -> BoxFuture<'_, Result<Option<crate::Boost>, Failure>>;

    /// 同じアカウントが同じ投稿をブーストしているか、投稿がないか、アカウントが削除済みなら何もしない
    ///
    /// 公開範囲を[絞った](crate::Visibility::is_open)投稿のブーストは渡されない。
    fn insert_boost<'a>(
        &'a self,
        boost: &'a crate::Boost,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    /// ブーストと、その通知を消す。ブーストがなければ何もしない。
    fn delete_boost(
        &self,
        id: crate::BoostId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>>;
}

pub trait Bookmarks: Send + Sync {
    /// 同じ投稿をブックマークしているか、投稿がなければ何もしない
    fn insert_bookmark<'a>(
        &'a self,
        bookmark: &'a crate::Bookmark,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    fn delete_bookmark(
        &self,
        account: AccountId,
        post: PostId,
    ) -> BoxFuture<'_, Result<(), Failure>>;

    /// `account` がブックマークした投稿を、ブックマークの ID の大きい順に返す。項目の位置は、ブックマークの ID である。
    ///
    /// [`PostView::is_visible_to`](crate::PostView::is_visible_to) が成り立たない投稿は含まない。
    fn bookmarks(
        &self,
        account: AccountId,
        before: Option<Position>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<crate::TimelineEntry>, Failure>>;
}

pub trait Notifications: Send + Sync {
    /// 利用者が見た最も新しい通知を `latest` にする。すでに見た通知より古ければ何もしない。
    fn mark_notifications_read(
        &self,
        recipient: AccountId,
        latest: crate::NotificationId,
    ) -> BoxFuture<'_, Result<(), Failure>>;

    /// `recipient` への通知を、ID の大きい順に返す
    ///
    /// 次のアカウントがした通知は含まない。`recipient` がブロックかミュートしているアカウント、凍結か削除したアカウント、
    /// 連合を遮断したホストのアカウント。[`PostView::is_visible_to`](crate::PostView::is_visible_to) が
    /// 成り立たない投稿についての通知も含まない。
    fn list_notifications(
        &self,
        recipient: AccountId,
        before: Option<crate::NotificationId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<crate::NotificationView>, Failure>>;
}

/// 利用者ごとのブロックとミュート
///
/// ホストへの制限が及ぶ範囲は、[`Host::covers`] で決まる。
pub trait Restrictions: Send + Sync {
    /// 制限を加える。[`Block`](crate::RestrictionKind::Block) なら、相手との間のフォローを両方の向きで消す。
    ///
    /// 同じ制限がすでにあれば何もしない。
    fn insert_restriction<'a>(
        &'a self,
        account: AccountId,
        restriction: &'a crate::Restriction,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    fn delete_restriction<'a>(
        &'a self,
        account: AccountId,
        restriction: &'a crate::Restriction,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    fn list_restrictions(
        &self,
        account: AccountId,
    ) -> BoxFuture<'_, Result<Vec<crate::Restriction>, Failure>>;

    /// 同じ言葉がすでにあれば何もしない
    fn insert_muted_word<'a>(
        &'a self,
        account: AccountId,
        word: &'a crate::MutedWord,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    fn delete_muted_word<'a>(
        &'a self,
        account: AccountId,
        word: &'a crate::MutedWord,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    fn muted_words(
        &self,
        account: AccountId,
    ) -> BoxFuture<'_, Result<Vec<crate::MutedWord>, Failure>>;

    /// どちらかが、もう一方をアカウントかホストでブロックしているか
    fn is_blocked_between(
        &self,
        one: AccountId,
        other: AccountId,
    ) -> BoxFuture<'_, Result<bool, Failure>>;
}

pub trait MediaRecords: Send + Sync {
    /// 持ち主のファイルの大きさの合計が `max_total` を超えるなら、何もせずに `false` を返す
    fn insert_media<'a>(
        &'a self,
        media: &'a crate::Media,
        max_total: Option<u64>,
    ) -> BoxFuture<'a, Result<bool, Failure>>;

    /// 持ち主のファイルの大きさの合計
    fn total_upload_bytes(&self, owner: AccountId) -> BoxFuture<'_, Result<u64, Failure>>;

    /// 投稿にもアイコンにも使われていないファイルは、`viewer` がアップロードしたものだけを返す
    fn find_media<'a>(
        &'a self,
        key: &'a MediaKey,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'a, Result<Option<crate::Media>, Failure>>;

    /// `uploaded_before` より前にアップロードされ、投稿にもアイコンにも使われていないファイル
    fn unused_media(
        &self,
        uploaded_before: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<Vec<MediaKey>, Failure>>;

    fn delete_media<'a>(&'a self, key: &'a MediaKey) -> BoxFuture<'a, Result<(), Failure>>;
}

/// 遮断したホストが及ぶ範囲は、[`Host::covers`] で決まる
pub trait Administration: Send + Sync {
    /// 保存していなければ、既定の設定を返す
    fn settings(&self) -> BoxFuture<'_, Result<crate::Settings, Failure>>;

    fn save_settings<'a>(
        &'a self,
        settings: &'a crate::Settings,
    ) -> BoxFuture<'a, Result<(), Failure>>;

    /// 凍結するときは、利用者のログインと、使われていない招待もすべて消す
    fn set_suspended(&self, id: AccountId, suspended: bool) -> BoxFuture<'_, Result<(), Failure>>;

    /// 凍結した利用者も含めて、ユーザー名の順に返す
    fn list_local_users(&self) -> BoxFuture<'_, Result<Vec<crate::LocalUser>, Failure>>;

    /// 遮断するホストを加え、そのホストのアカウントとのフォローをすべて消す
    fn block_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>>;

    fn unblock_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>>;

    fn blocked_hosts(&self) -> BoxFuture<'_, Result<Vec<Host>, Failure>>;

    /// 許可リストに加える。フォローなどは変えない。
    fn allow_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>>;

    fn disallow_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>>;

    fn allowed_hosts(&self) -> BoxFuture<'_, Result<Vec<Host>, Failure>>;
}

/// 他のサーバーのアカウントを探す
pub trait Directory: Send + Sync {
    /// 見つけたアカウントを、保存してから返す
    ///
    /// URL がこのインスタンスのアカウントを指すこともある。連合してはいけないホストには問い合わせない。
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

/// メールを送る
pub trait Mailer: Send + Sync {
    /// 送信先に渡せたら成功とする。相手に届いたかはわからない。
    fn send<'a>(&'a self, mail: &'a crate::Mail) -> BoxFuture<'a, Result<(), Failure>>;
}

/// アップロードされたファイルを、公開してよい内容にする
pub trait MediaCleaner: Send + Sync {
    /// 撮影した場所などの情報を取り除く。見た目の向きは変えない。
    ///
    /// 受け付ける形式でなければ `None` を返す。
    fn clean(&self, bytes: Vec<u8>) -> BoxFuture<'_, Result<Option<crate::CleanMedia>, Failure>>;
}

/// ファイルの中身の保存先
pub trait Blobs: Send + Sync {
    fn put<'a>(&'a self, key: &'a MediaKey, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), Failure>>;

    /// `range` のバイトを読み始める。`range` は空ではなく、ファイルの大きさを超えない。
    fn get<'a>(
        &'a self,
        key: &'a MediaKey,
        range: std::ops::Range<u64>,
    ) -> BoxFuture<'a, Result<Option<Box<dyn BlobReader>>, Failure>>;

    /// なければ何もしない
    fn delete<'a>(&'a self, key: &'a MediaKey) -> BoxFuture<'a, Result<(), Failure>>;
}

/// ファイルの中身を、先頭から少しずつ読む
pub trait BlobReader: Send {
    /// 続きを返す。最後まで読み終えていれば `None` を返す。
    fn read(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Failure>>;
}

pub trait PasswordHasher: Send + Sync {
    /// 元のパスワードを推測できない文字列にする
    fn hash(&self, password: String) -> BoxFuture<'_, Result<String, Failure>>;

    /// `hash` が `password` から作られたか
    fn verify(&self, password: String, hash: String) -> BoxFuture<'_, Result<bool, Failure>>;
}

pub trait Clock: Send + Sync {
    fn now(&self) -> std::time::SystemTime;
}

pub trait Random: Send + Sync {
    /// 推測できない乱数で `buf` を埋める
    fn fill(&self, buf: &mut [u8]);
}
