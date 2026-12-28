use crate::{AccountId, Effects, Error, Event, NotificationKind, PostId};

crate::define_id! {
    /// リアクションの ID。取り消して付け直すと新しくなる。
    ReactionId
}

/// 絵文字 1 つ
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Emoji(String);

impl Emoji {
    /// 絵文字 1 つでなければ `None` を返す。見た目が同じ絵文字は、同じ値にそろえる。
    pub fn parse(text: &str) -> Option<Self> {
        const JOINER: char = '\u{200d}';
        const COLORED: char = '\u{fe0f}';
        const KEYCAP: char = '\u{20e3}';
        let is_flag_letter = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
        let is_base = |c: char| {
            matches!(u32::from(c),
                0xa9 | 0xae | 0x203c..=0x2bff | 0x3030 | 0x303d | 0x3297 | 0x3299 | 0x1f000..=0x1faff)
        };
        let mut previous = None;
        for c in text.chars() {
            let is_valid = match previous {
                None => is_base(c) || (text.ends_with(KEYCAP) && "0123456789#*".contains(c)),
                Some(JOINER) => is_base(c),
                Some(previous) => {
                    // 肌の色、地域の旗を表す文字は、直前の絵文字の一部になる
                    matches!(u32::from(c), 0x1f3fb..=0x1f3ff | 0xe0020..=0xe007f)
                        || matches!(c, JOINER | COLORED | KEYCAP)
                        || (is_flag_letter(c)
                            && is_flag_letter(previous)
                            && text.chars().count() == 2)
                }
            };
            if !is_valid {
                return None;
            }
            previous = Some(c);
        }
        if previous.is_none_or(|last| last == JOINER) || text.chars().count() > 16 {
            return None;
        }
        let mut emoji = text.to_owned();
        if text.chars().count() == 1 && text < "\u{1f000}" {
            emoji.push(COLORED);
        }
        Some(Self(emoji))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `account` が `post` に付けたリアクション
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaction {
    pub id: ReactionId,
    pub account: AccountId,
    pub post: PostId,
    /// `None` は、いいねを表す
    pub emoji: Option<Emoji>,
}

impl crate::Instance {
    /// このインスタンスの `account` が、投稿にいいねか絵文字のリアクションを付ける。すでに付けていれば何もしない。
    pub async fn react(
        &self,
        account: AccountId,
        post: PostId,
        emoji: Option<Emoji>,
    ) -> Result<(), Error> {
        self.add_reaction(account, post, emoji, true).await
    }

    /// 他のサーバーの `account` が、投稿にリアクションを付けた
    pub async fn receive_reaction(
        &self,
        account: AccountId,
        post: PostId,
        emoji: Option<Emoji>,
    ) -> Result<(), Error> {
        match self.add_reaction(account, post, emoji, false).await {
            Err(Error::Rejected(_)) => Ok(()),
            result => result,
        }
    }

    async fn add_reaction(
        &self,
        account: AccountId,
        post: PostId,
        emoji: Option<Emoji>,
        announces: bool,
    ) -> Result<(), Error> {
        let author = self.view_post(post, Some(account)).await?.post.author;
        let reaction = Reaction {
            id: ReactionId::new(self.ports.clock.now(), &*self.ports.random),
            account,
            post,
            emoji: emoji.clone(),
        };
        let effects = Effects {
            events: announces
                .then(|| Event::Reacted(reaction.clone()))
                .into_iter()
                .collect(),
            notifications: vec![self.notification(
                author,
                account,
                NotificationKind::Reacted(post, emoji),
            )],
            ..Effects::default()
        };
        self.ports.store.insert_reaction(&reaction, effects).await?;
        Ok(())
    }

    /// このインスタンスの `account` が、投稿に付けたリアクションを取り消す
    pub async fn cancel_reaction(
        &self,
        account: AccountId,
        post: PostId,
        emoji: Option<&Emoji>,
    ) -> Result<(), Error> {
        if let Some(reaction) = self.ports.store.find_reaction(account, post, emoji).await? {
            let effects = Effects {
                events: vec![Event::ReactionCancelled(reaction.clone())],
                ..Effects::default()
            };
            self.ports
                .store
                .delete_reaction(reaction.id, effects)
                .await?;
        }
        Ok(())
    }

    /// 他のサーバーの `account` が、投稿に付けたリアクションを取り消した
    pub async fn receive_cancelled_reaction(
        &self,
        account: AccountId,
        post: PostId,
        emoji: Option<&Emoji>,
    ) -> Result<(), Error> {
        if let Some(reaction) = self.ports.store.find_reaction(account, post, emoji).await? {
            self.ports
                .store
                .delete_reaction(reaction.id, Effects::default())
                .await?;
        }
        Ok(())
    }
}
