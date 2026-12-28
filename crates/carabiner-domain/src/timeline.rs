use crate::{AccountId, Error, PostView};

/// 投稿の一覧の中の位置。大きいほど新しい。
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
    /// 投稿の ID か、ブーストの ID
    pub position: Position,
    pub view: PostView,
    /// ブーストによって現れた項目なら、ブーストしたアカウント
    pub boosted_by: Option<crate::Account>,
}

impl crate::Instance {
    /// `viewer` 自身の投稿と、フォローしているアカウントの投稿とブーストを、新しい順に返す
    ///
    /// `before` を渡すと、それより古い項目だけを返す。同じ投稿が続けて現れないように、一度に返す中では
    /// 最も新しい項目だけを残す。そのため、`limit` より少なくても、より古い項目が残っていることがある。
    pub async fn home_timeline(
        &self,
        viewer: AccountId,
        before: Option<crate::Position>,
        limit: u32,
    ) -> Result<Vec<TimelineEntry>, Error> {
        let mut entries = self
            .ports
            .store
            .home_timeline(viewer, before, limit)
            .await?;
        let mut shown = std::collections::HashSet::new();
        entries.retain(|entry| shown.insert(entry.view.post.id));
        Ok(entries)
    }

    /// `account` の投稿とブーストのうち、`viewer` が見られるものを新しい順に返す
    pub async fn account_timeline(
        &self,
        account: AccountId,
        viewer: Option<AccountId>,
        before: Option<crate::Position>,
        limit: u32,
    ) -> Result<Vec<TimelineEntry>, Error> {
        Ok(self
            .ports
            .store
            .account_timeline(account, viewer, before, limit)
            .await?)
    }
}
