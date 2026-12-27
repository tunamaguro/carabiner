/// 他のサーバーに伝えることがあるかもしれない出来事
///
/// 出来事は、それを起こした変更と一緒に保存する。保存した出来事は、あとで必ず
/// [`Federation::announce`](crate::port::Federation::announce) に渡る。
/// 相手がこのインスタンスのアカウントだけなら、伝える先はない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    PostPublished(crate::PostId),
    FollowRequested(crate::Follow),
    FollowAccepted(crate::Follow),
    FollowRejected(crate::Follow),
    /// フォローまたはフォローの申請を、申請した側が取り消した
    FollowCancelled(crate::Follow),
}
