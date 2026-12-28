use crate::{AccountId, Error, PostView};

/// 一覧の中の位置。大きいほど新しい。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position(i64);

impl Position {
    pub fn from_i64(position: i64) -> Self {
        Self(position)
    }

    pub fn as_i64(self) -> i64 {
        self.0
    }
}

/// 投稿の一覧の 1 項目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineEntry {
    /// 投稿、ブースト、ブックマークのうち、項目を一覧に加えたものの ID
    pub position: Position,
    pub view: PostView,
    /// ブーストによって現れた項目なら、ブーストしたアカウント
    pub boosted_by: Option<crate::Account>,
}

/// 新しい順に並ぶ一覧の、ひと続きの部分
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeline {
    /// ミュートした言葉を含む投稿などを除くので、求めた件数より少ないことがある
    pub entries: Vec<TimelineEntry>,
    /// より古い項目が残っていれば、続きを求めるときに `before` に渡す位置
    pub next: Option<Position>,
}

impl Timeline {
    /// 求められた `limit` より 1 件多く調べた結果から作る
    pub(crate) fn new(mut entries: Vec<TimelineEntry>, limit: u32) -> Self {
        let has_older = entries.len() > limit as usize;
        entries.truncate(limit as usize);
        let last = entries.last().filter(|_| has_older);
        Self {
            next: last.map(|entry| entry.position),
            entries,
        }
    }
}

impl crate::Instance {
    /// `viewer` 自身の投稿と、フォローしているアカウントの投稿とブーストを、新しい順に返す
    ///
    /// `before` を渡すと、それより古い項目だけを返す。同じ投稿が続けて現れないように、一度に返す中では
    /// 最も新しい項目だけを残す。
    pub async fn home_timeline(
        &self,
        viewer: AccountId,
        before: Option<Position>,
        limit: u32,
    ) -> Result<Timeline, Error> {
        let store = &self.ports.store;
        let entries = store.home_timeline(viewer, before, limit + 1).await?;
        let mut timeline = Timeline::new(entries, limit);
        let muted_words = store.muted_words(viewer).await?;
        let mut shown = std::collections::HashSet::new();
        timeline.entries.retain(|TimelineEntry { view, .. }| {
            let is_muted = muted_words
                .iter()
                .any(|word| word.hides(viewer, &view.post));
            !is_muted && shown.insert(view.post.id)
        });
        Ok(timeline)
    }

    /// このインスタンスのアカウントの公開の投稿を、新しい順に返す
    pub async fn local_timeline(
        &self,
        viewer: AccountId,
        before: Option<Position>,
        limit: u32,
    ) -> Result<Timeline, Error> {
        let store = &self.ports.store;
        let entries = store.local_timeline(viewer, before, limit + 1).await?;
        let mut timeline = Timeline::new(entries, limit);
        let muted_words = store.muted_words(viewer).await?;
        timeline.entries.retain(|TimelineEntry { view, .. }| {
            !muted_words
                .iter()
                .any(|word| word.hides(viewer, &view.post))
        });
        Ok(timeline)
    }

    /// `account` の投稿とブーストのうち、`viewer` が見られるものを新しい順に返す
    ///
    /// `viewer` が `None` なら、[`PostView::is_shown_to_visitors`] が成り立つ投稿だけを返す。
    pub async fn account_timeline(
        &self,
        account: AccountId,
        viewer: Option<AccountId>,
        before: Option<Position>,
        limit: u32,
    ) -> Result<Timeline, Error> {
        let store = &self.ports.store;
        let entries = store.account_timeline(account, viewer, before, limit + 1);
        let mut timeline = Timeline::new(entries.await?, limit);
        if viewer.is_none() {
            let entries = &mut timeline.entries;
            entries.retain(|entry| entry.view.is_shown_to_visitors());
        }
        Ok(timeline)
    }
}
