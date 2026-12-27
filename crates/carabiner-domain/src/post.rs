use crate::{AccountId, Error, Rejection, RichText};

crate::define_id! {
    /// 投稿の ID。投稿した時刻から作るので、ID の順がほぼ投稿の順になる。
    ///
    /// 他のサーバーの投稿には、投稿された時刻と今の時刻のうち早いほうから作る。未来の日付の投稿が、
    /// いつまでもタイムラインの先頭に残らないようにするためである。
    PostId
}

/// 投稿の公開範囲
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// 誰でも見られる
    Public,
    /// 誰でも見られるが、公開の一覧には載せない
    Unlisted,
    /// 投稿者のフォロワーと、メンションされた人だけが見られる
    Followers,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub id: PostId,
    pub author: AccountId,
    pub body: RichText,
    pub visibility: Visibility,
    /// 返信先の投稿。まだ保存していない投稿のこともある。
    pub in_reply_to: Option<PostId>,
    /// 投稿を名指しで届ける相手。返信なら、返信先の投稿者を含む。
    pub mentions: Vec<AccountId>,
    pub published_at: std::time::SystemTime,
    /// 他のサーバーにある元の投稿のページ。このインスタンスの投稿なら `None`。
    pub origin_url: Option<crate::WebUrl>,
}

impl Post {
    /// `viewer` がこの投稿を見られるか。`None` は、誰なのかを確かめられない人である。
    pub fn is_visible_to(&self, viewer: Option<AccountId>, viewer_follows_author: bool) -> bool {
        match self.visibility {
            Visibility::Public | Visibility::Unlisted => true,
            Visibility::Followers => viewer.is_some_and(|viewer| {
                viewer == self.author || viewer_follows_author || self.mentions.contains(&viewer)
            }),
        }
    }
}

/// 利用者がこれから投稿する内容
#[derive(Debug, Clone)]
pub struct Draft {
    pub text: String,
    pub visibility: Visibility,
    pub in_reply_to: Option<PostId>,
}

/// 見る人にとっての投稿
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostView {
    pub post: Post,
    pub author: crate::Account,
    /// 見る人が投稿者のフォロワーか
    pub viewer_follows_author: bool,
}

impl crate::Instance {
    /// このインスタンスの `author` が投稿する
    ///
    /// 本文の `@user` と `@user@host` は、見つかったアカウントへのメンションになる。見つからなければ、ただの文字として残す。
    pub async fn publish(&self, author: AccountId, draft: Draft) -> Result<Post, Error> {
        let text = draft.text.trim();
        if text.is_empty() {
            return Err(Rejection::EmptyPost.into());
        }
        if text.chars().count() > 5000 {
            return Err(Rejection::PostTooLong.into());
        }
        let mut mentions = Vec::new();
        if let Some(parent) = draft.in_reply_to {
            mentions.push(self.view_post(parent, Some(author)).await?.post.author);
        }
        let mut spans = Vec::new();
        for (range, token) in crate::text::find_tokens(text) {
            let kind = match token {
                crate::text::Token::Url(url) => crate::SpanKind::Link(url),
                crate::text::Token::Handle(handle) => {
                    let query = crate::AccountQuery::Handle(handle);
                    // 相手のサーバーに問い合わせられなくても、投稿はできるようにする
                    let Ok(account) = self.look_up_account(&query).await else {
                        continue;
                    };
                    mentions.push(account.id);
                    crate::SpanKind::Mention(account.id)
                }
            };
            spans.push(crate::Span {
                start: range.start,
                end: range.end,
                kind,
            });
        }
        mentions.sort_unstable();
        mentions.dedup();
        mentions.retain(|mentioned| *mentioned != author);

        let published_at = self.ports.clock.now();
        let mut post = Post {
            id: PostId::new(published_at, &*self.ports.random),
            author,
            body: RichText::new(text.to_owned(), spans),
            visibility: draft.visibility,
            in_reply_to: draft.in_reply_to,
            mentions,
            published_at,
            origin_url: None,
        };
        while !self
            .ports
            .store
            .insert_post(&post, Some(crate::Event::PostPublished(post.id)))
            .await?
        {
            post.id = PostId::new(published_at, &*self.ports.random);
        }
        Ok(post)
    }

    /// 他のサーバーから投稿を受け取る。同じ ID の投稿があれば何もしない。
    ///
    /// このインスタンスの誰にも関わりのない投稿は保存せず、`false` を返す。
    pub async fn receive_post(&self, post: &Post) -> Result<bool, Error> {
        if !self.ports.store.is_relevant(post).await? {
            return Ok(false);
        }
        self.ports.store.insert_post(post, None).await?;
        Ok(true)
    }

    /// 投稿を見る。見る権利がない投稿は、存在しない投稿と区別しない。
    pub async fn view_post(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
    ) -> Result<PostView, Error> {
        self.ports
            .store
            .find_post(id, viewer)
            .await?
            .filter(|view| view.post.is_visible_to(viewer, view.viewer_follows_author))
            .ok_or(Rejection::PostNotFound.into())
    }

    /// 投稿を含む返信の連なりのうち、`viewer` が見られるものを古い順に返す
    pub async fn thread(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
    ) -> Result<Vec<PostView>, Error> {
        self.view_post(id, viewer).await?;
        let mut views = self.ports.store.find_thread(id, viewer).await?;
        views.retain(|view| view.post.is_visible_to(viewer, view.viewer_follows_author));
        views.sort_by_key(|view| (view.post.published_at, view.post.id));
        Ok(views)
    }

    /// `viewer` 自身とフォローしているアカウントの投稿を、新しい順に返す
    ///
    /// `before` を渡すと、それより古い投稿だけを返す。
    pub async fn home_timeline(
        &self,
        viewer: AccountId,
        before: Option<PostId>,
        limit: u32,
    ) -> Result<Vec<PostView>, Error> {
        Ok(self
            .ports
            .store
            .home_timeline(viewer, before, limit)
            .await?)
    }
}
