use crate::{
    AccountId, Effects, Error, Event, NotificationKind, Rejection, RichText, VisitorAccess,
};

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
    /// メンションされた人だけが見られる
    Direct,
}

impl Visibility {
    /// 誰でも見られる投稿か。ブーストできるのは、誰でも見られる投稿だけである。
    pub fn is_open(self) -> bool {
        matches!(self, Self::Public | Self::Unlisted)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub id: PostId,
    pub author: AccountId,
    /// 注意書き。あれば、見る人が開くまで本文と添付を隠す。空なら、注意の理由が書かれていない。
    pub warning: Option<String>,
    pub body: RichText,
    pub visibility: Visibility,
    /// 返信先の投稿。まだ保存していない投稿のこともある。
    pub in_reply_to: Option<PostId>,
    /// 投稿を名指しで届ける相手。返信なら、返信先の投稿者を含む。
    pub mentions: Vec<AccountId>,
    pub attachments: Vec<crate::Attachment>,
    /// 投票など、このサーバーでは表せない内容が元の投稿にある
    pub is_partial: bool,
    pub published_at: std::time::SystemTime,
    /// 最後に編集した時刻
    pub edited_at: Option<std::time::SystemTime>,
    /// 他のサーバーにある元の投稿のページ。このインスタンスの投稿なら `None`。
    pub origin_url: Option<crate::WebUrl>,
}

/// 利用者がこれから投稿する内容
#[derive(Debug, Clone)]
pub struct Draft {
    /// 注意書き。なければ空にする。
    pub warning: String,
    pub text: String,
    pub visibility: Visibility,
    pub in_reply_to: Option<PostId>,
    pub attachments: Vec<DraftAttachment>,
}

#[derive(Debug, Clone)]
pub struct DraftAttachment {
    pub media: crate::MediaKey,
    /// 代替テキスト。なければ空にする。
    pub description: String,
}

/// 投稿の編集。公開範囲と添付は変えられない。
#[derive(Debug, Clone)]
pub struct Edit {
    /// 注意書き。なければ空にする。
    pub warning: String,
    pub text: String,
}

/// 見る人にとっての投稿
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostView {
    pub post: Post,
    pub author: crate::Account,
    pub relation: AuthorRelation,
    pub reactions: Vec<ReactionCount>,
    pub boosts: u64,
    pub boosted_by_viewer: bool,
    pub bookmarked_by_viewer: bool,
}

/// 見る人と投稿者の関係。見る人がログインしていなければ、どれも成り立たない。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AuthorRelation {
    /// 見る人は、投稿者のフォロワーである。承認待ちは含まない。
    pub follows: bool,
    /// 投稿者は、見る人をブロックしている
    pub blocked_by: bool,
    /// 見る人は、投稿者をブロックかミュートしている
    pub hides: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionCount {
    /// `None` は、いいねを表す
    pub emoji: Option<crate::Emoji>,
    pub count: u64,
    pub by_viewer: bool,
}

/// 投稿と、その返信元と、その投稿から続く返信
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub posts: Vec<PostView>,
    /// 件数の上限に達したので、さらに前の返信元を省いた
    pub omits_ancestors: bool,
    /// 件数の上限に達したので、返信の一部を省いた
    pub omits_replies: bool,
}

impl PostView {
    /// `viewer` がこの投稿を見られるか。`None` は、誰なのかを確かめられない相手である。
    pub fn is_visible_to(&self, viewer: Option<AccountId>) -> bool {
        let is_named = viewer.is_some_and(|viewer| {
            viewer == self.post.author || self.post.mentions.contains(&viewer)
        });
        let is_addressed = match self.post.visibility {
            Visibility::Public | Visibility::Unlisted => true,
            Visibility::Followers => is_named || self.relation.follows,
            Visibility::Direct => is_named,
        };
        is_addressed && !self.relation.blocked_by
    }

    /// ログインしていない人向けのページで、この投稿を見せてよいか
    ///
    /// 投稿者の設定に従う。他のサーバーは設定によらず投稿を取得できるので、これは秘密を守る手段ではない。
    pub fn is_shown_to_visitors(&self) -> bool {
        match self.post.visibility {
            Visibility::Public => self.author.shown_to_visitors != VisitorAccess::Nothing,
            Visibility::Unlisted => {
                self.author.shown_to_visitors == VisitorAccess::PublicAndUnlisted
            }
            Visibility::Followers | Visibility::Direct => false,
        }
    }
}

impl crate::Instance {
    /// このインスタンスの `author` が投稿する
    ///
    /// 本文の `@user` と `@user@host` は、見つかったアカウントへのメンションになる。見つからなければ、ただの文字として残す。
    pub async fn publish(&self, author: AccountId, draft: Draft) -> Result<Post, Error> {
        let warning = checked_warning(&draft.warning, &draft.text)?;
        if draft.attachments.len() > 4 {
            return Err(Rejection::TooManyAttachments.into());
        }
        let descriptions = draft.attachments.iter().map(|file| &file.description);
        if descriptions
            .into_iter()
            .any(|text| text.chars().count() > 1500)
        {
            return Err(Rejection::DescriptionTooLong.into());
        }
        let mut mentions = Vec::new();
        if let Some(parent) = draft.in_reply_to {
            mentions.push(self.view_post(parent, Some(author)).await?.post.author);
        }
        let body = self.compose(&draft.text).await?;
        if body.text().is_empty() && draft.attachments.is_empty() {
            return Err(Rejection::EmptyPost.into());
        }
        mentions.extend(mentioned_in(&body));
        mentions.sort_unstable();
        mentions.dedup();
        mentions.retain(|mentioned| *mentioned != author);

        let mut attachments = Vec::with_capacity(draft.attachments.len());
        for attachment in draft.attachments {
            attachments.push(crate::Attachment::Stored {
                file: self.owned_media(author, &attachment.media).await?,
                description: attachment.description,
            });
        }
        let published_at = self.ports.clock.now();
        let mut post = Post {
            id: PostId::new(published_at, &*self.ports.random),
            author,
            warning,
            body,
            visibility: draft.visibility,
            in_reply_to: draft.in_reply_to,
            mentions,
            attachments,
            is_partial: false,
            published_at,
            edited_at: None,
            origin_url: None,
        };
        loop {
            let effects = Effects {
                events: vec![Event::PostPublished(post.id)],
                notifications: self.notify_mentioned(&post, &[]),
                ..Effects::default()
            };
            if self.ports.store.insert_post(&post, effects).await? {
                return Ok(post);
            }
            post.id = PostId::new(published_at, &*self.ports.random);
        }
    }

    /// 自分の投稿の本文と注意書きを変える。ほかの人の投稿なら断る。
    ///
    /// 編集で新しくメンションした人にも届ける。編集の前にメンションしていた人は、本文から消しても宛先に残る。
    pub async fn edit_post(&self, author: AccountId, id: PostId, edit: Edit) -> Result<(), Error> {
        let mut post = self.view_post(id, Some(author)).await?.post;
        if post.author != author {
            return Err(Rejection::NotPermitted.into());
        }
        let warning = checked_warning(&edit.warning, &edit.text)?;
        let body = self.compose(&edit.text).await?;
        if body.text().is_empty() && post.attachments.is_empty() {
            return Err(Rejection::EmptyPost.into());
        }
        if warning == post.warning && body == post.body {
            return Ok(());
        }
        let former_mentions = post.mentions.clone();
        post.mentions.extend(mentioned_in(&body));
        post.mentions.sort_unstable();
        post.mentions.dedup();
        post.mentions.retain(|mentioned| *mentioned != author);
        post.warning = warning;
        post.body = body;
        post.edited_at = Some(self.ports.clock.now());
        let effects = Effects {
            events: vec![Event::PostEdited(id)],
            notifications: self.notify_mentioned(&post, &former_mentions),
            ..Effects::default()
        };
        Ok(self.ports.store.update_post(&post, effects).await?)
    }

    /// 他のサーバーの投稿が編集された
    ///
    /// 投稿が保存されていなければ、何もせずに `false` を返す。すでに受け取った編集より古ければ何もしない。
    /// `edited_at` がなければ、投票の数の更新などであり、編集ではないので何もしない。
    pub async fn receive_edited_post(&self, post: &Post) -> Result<bool, Error> {
        let Some(view) = self.ports.store.find_post(post.id, None).await? else {
            return Ok(false);
        };
        if view.post.author == post.author && post.edited_at.is_some() {
            let effects = Effects {
                notifications: self.notify_mentioned(post, &view.post.mentions),
                ..Effects::default()
            };
            self.ports.store.update_post(post, effects).await?;
        }
        Ok(true)
    }

    /// 書かれた文章から URL とメンションを見つけ、装飾にする
    pub(crate) async fn compose(&self, written: &str) -> Result<RichText, Error> {
        let written = written.replace(|c: char| c.is_control() && c != '\n', "");
        let text = written.trim();
        let mut spans = Vec::new();
        for (range, token) in crate::text::find_tokens(text) {
            let kind = match token {
                crate::text::Token::Url(url) => crate::SpanKind::Link(url),
                crate::text::Token::Handle(handle) => {
                    let query = crate::AccountQuery::Handle(handle);
                    // 相手のサーバーに問い合わせられなくても、投稿はできるようにする
                    match self.look_up_account(&query).await {
                        Ok(account) => crate::SpanKind::Mention(account.id),
                        Err(_) => continue,
                    }
                }
            };
            spans.push(crate::Span {
                start: range.start,
                end: range.end,
                kind,
            });
        }
        Ok(RichText::new(text.to_owned(), spans))
    }

    /// メンションした人に知らせる。すでに知らせた `former` には、もう知らせない。
    pub(crate) fn notify_mentioned(
        &self,
        post: &Post,
        former: &[AccountId],
    ) -> Vec<crate::Notification> {
        post.mentions
            .iter()
            .filter(|mentioned| !former.contains(mentioned))
            .map(|mentioned| {
                self.notification(
                    *mentioned,
                    post.author,
                    NotificationKind::Mentioned(post.id),
                )
            })
            .collect()
    }

    /// 自分の投稿を削除する。ほかの人の投稿なら断る。
    pub async fn delete_post(&self, author: AccountId, id: PostId) -> Result<(), Error> {
        let post = self.view_post(id, Some(author)).await?.post;
        if post.author != author {
            return Err(Rejection::NotPermitted.into());
        }
        let effects = Effects {
            events: vec![Event::PostDeleted {
                id,
                author,
                visibility: post.visibility,
                involved: self.ports.store.involved_accounts(id).await?,
            }],
            ..Effects::default()
        };
        Ok(self.ports.store.delete_post(id, effects).await?)
    }

    /// 他のサーバーの `author` が、投稿を削除した
    ///
    /// 投稿よりも先に届いたら、あとから届く投稿を保存しない。`author` の投稿でなければ何もしない。
    pub async fn receive_deleted_post(&self, author: AccountId, id: PostId) -> Result<(), Error> {
        Ok(self.ports.store.delete_received_post(id, author).await?)
    }

    /// 他のサーバーの投稿が、このインスタンスの誰かに関わるか
    ///
    /// 関わらない投稿は保存しない。返信元を探すなどの手間をかける前に確かめるために使う。
    pub async fn is_relevant(&self, post: &Post) -> Result<bool, Error> {
        Ok(self.ports.store.is_relevant(post).await?)
    }

    /// 他のサーバーから投稿を受け取る。同じ ID の投稿があれば、それより新しい編集だけを反映する。
    ///
    /// このインスタンスの誰にも関わりのない投稿は保存せず、`false` を返す。
    pub async fn receive_post(&self, post: &Post) -> Result<bool, Error> {
        if !self.is_relevant(post).await? {
            return Ok(false);
        }
        let effects = Effects {
            notifications: self.notify_mentioned(post, &[]),
            ..Effects::default()
        };
        if !self.ports.store.insert_post(post, effects).await? {
            self.receive_edited_post(post).await?;
        }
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
            .filter(|view| view.is_visible_to(viewer))
            .ok_or(Rejection::PostNotFound.into())
    }

    /// 投稿を含む返信の連なりのうち、`viewer` が見られるものを、古い順に `limit` 件まで返す
    ///
    /// `viewer` がブロックかミュートしている投稿者の投稿と、ミュートした言葉を含む投稿は、`id` の投稿を除いて含まない。
    /// `viewer` が `None` なら、[`PostView::is_shown_to_visitors`] が成り立つ投稿だけを返す。
    pub async fn thread(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
        limit: u32,
    ) -> Result<Thread, Error> {
        let opened = self.view_post(id, viewer).await?;
        if viewer.is_none() && !opened.is_shown_to_visitors() {
            return Err(Rejection::PostNotFound.into());
        }
        let muted_words = match viewer {
            Some(viewer) => self.ports.store.muted_words(viewer).await?,
            None => Vec::new(),
        };
        let mut thread = self.ports.store.find_thread(id, viewer, limit).await?;
        thread.posts.retain(|view| match viewer {
            _ if view.post.id == id => true,
            Some(viewer) => {
                view.is_visible_to(Some(viewer))
                    && !view.relation.hides
                    && !muted_words
                        .iter()
                        .any(|word| word.hides(viewer, &view.post))
            }
            None => view.is_shown_to_visitors(),
        });
        let posts = &mut thread.posts;
        posts.sort_by_key(|view| (view.post.published_at, view.post.id));
        Ok(thread)
    }
}

/// 注意書きを整え、本文との長さの合計を確かめる
fn checked_warning(warning: &str, text: &str) -> Result<Option<String>, Rejection> {
    let warning = warning.trim().replace(|c: char| c.is_control(), " ");
    if warning.chars().count() + text.chars().count() > 5000 {
        return Err(Rejection::PostTooLong);
    }
    Ok((!warning.is_empty()).then_some(warning))
}

fn mentioned_in(body: &RichText) -> impl Iterator<Item = AccountId> {
    body.spans().iter().filter_map(|span| match span.kind {
        crate::SpanKind::Mention(account) => Some(account),
        crate::SpanKind::Link(_) => None,
    })
}
