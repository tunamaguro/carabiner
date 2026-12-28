use crate::{AccountId, Error, PostId};

crate::define_id! {
    /// ブックマークの ID
    BookmarkId
}

/// `account` が、あとで見返すために残した `post`。ほかの人には見えない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bookmark {
    pub id: BookmarkId,
    pub account: AccountId,
    pub post: PostId,
}

impl crate::Instance {
    /// 投稿をブックマークする。すでにしていれば何もしない。
    pub async fn bookmark(&self, account: AccountId, post: PostId) -> Result<(), Error> {
        self.view_post(post, Some(account)).await?;
        let bookmark = Bookmark {
            id: BookmarkId::new(self.ports.clock.now(), &*self.ports.random),
            account,
            post,
        };
        Ok(self.ports.store.insert_bookmark(&bookmark).await?)
    }

    pub async fn remove_bookmark(&self, account: AccountId, post: PostId) -> Result<(), Error> {
        Ok(self.ports.store.delete_bookmark(account, post).await?)
    }

    /// `account` がブックマークした投稿を、ブックマークした時刻の新しい順に返す
    pub async fn bookmarks(
        &self,
        account: AccountId,
        before: Option<crate::Position>,
        limit: u32,
    ) -> Result<crate::Timeline, Error> {
        let entries = self
            .ports
            .store
            .bookmarks(account, before, limit + 1)
            .await?;
        Ok(crate::Timeline::new(entries, limit))
    }
}
