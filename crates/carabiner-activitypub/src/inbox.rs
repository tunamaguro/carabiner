//! 他のサーバーから届いたアクティビティを受け取る

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use carabiner_domain::{
    AccountId, Attachment, AttachmentKind, Emoji, Failure, FollowId, Post, PostId, RichText,
    Visibility, WebUrl,
};
use carabiner_job_queue::{Attempt, Job, JobFailure, Json, NewJob};
use serde_json::Value;

use crate::client::{
    KnownActor, PeerError, file_url, is_same_origin, items, page_url, parse_remote_uri, uri_of,
};
use crate::{PUBLIC, ReceivedActivity, Server};

/// 一度にさかのぼって取得する返信元の数の上限。相手のサーバーは、終わりのない返信の連なりを作れる。
const MAX_FETCHED_ANCESTORS: usize = 20;
/// 返信元を取得する時間の上限
const FETCH_TIMEOUT: Duration = Duration::from_secs(90);
/// 返信元のサーバーと通信できないときに、返信の保存を待たせて試し直す回数
const MAX_FETCH_ATTEMPTS: u32 = 3;
const MAX_MENTIONS: usize = 100;
const MAX_ATTACHMENTS: usize = 16;
const MAX_TITLE_CHARS: usize = 500;
const MAX_DESCRIPTION_CHARS: usize = 2000;

pub(crate) async fn inbox(
    State(server): State<Server>,
    uri: Uri,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<StatusCode, Response> {
    let activity: Value = serde_json::from_slice(&body)
        .map_err(|_| (StatusCode::BAD_REQUEST, "the body is not JSON").into_response())?;
    let sender = match server.verify(&Method::POST, &uri, &headers, &body).await {
        Ok(sender) => sender,
        // 消えたアカウントの鍵は取得できない。断ると、相手は削除の通知を送り続ける。
        Err(PeerError::Gone) if activity["type"] == "Delete" => return Ok(StatusCode::ACCEPTED),
        Err(e) => return Err(e.into_response()),
    };
    match server.receive(&sender, &activity).await {
        // 相手は、ほかの人の返信や削除を、自分の署名で転送することがある。断ると、送り直し続ける。
        Err(PeerError::Unacceptable(reason)) => tracing::debug!(reason, "ignored an activity"),
        received => received.map_err(IntoResponse::into_response)?,
    }
    Ok(StatusCode::ACCEPTED)
}

impl Server {
    /// 署名を確かめたアクティビティを処理する。扱わない種類のものは無視する。
    async fn receive(&self, sender: &KnownActor, activity: &Value) -> Result<(), PeerError> {
        const FORGED: PeerError =
            PeerError::Unacceptable("the activity does not belong to the signer");

        let is_own = |uri: &str| is_same_origin(uri, &sender.actor.uri);
        if uri_of(&activity["actor"]) != Some(&sender.actor.uri) {
            return Err(FORGED);
        }
        // 取り消しに使うので、ID のないアクティビティは受け取らない
        let id = activity["id"].as_str().filter(|id| is_own(id));
        let id = id.ok_or(FORGED)?;
        let object = &activity["object"];
        let object_uri = uri_of(object).unwrap_or_default();
        let store = &self.client.federation_store;
        match activity["type"].as_str().unwrap_or_default() {
            "Create" => {
                if !is_own(object_uri) {
                    return Err(FORGED);
                }
                if object.is_string() {
                    return self.enqueue(object_uri, None, None).await;
                }
                let Some(post) = self.read_note(object, sender).await? else {
                    return Ok(());
                };
                if self.find_missing_parent(&post).await?.is_some() {
                    self.enqueue(object_uri, Some(object), None).await?;
                } else {
                    let post = self.identify(post).await?;
                    self.instance.receive_post(&post).await?;
                }
            }
            "Update" if object_uri == sender.actor.uri => {
                let key_id = Some(&*sender.actor.key_id);
                self.client.save_actor(object, key_id).await?;
            }
            "Delete" if object_uri == sender.actor.uri => {
                self.instance.receive_deleted_account(sender.id).await?;
            }
            "Delete" => {
                if !is_own(object_uri) {
                    return Err(FORGED);
                }
                let post = match store.find_post_id(object_uri).await? {
                    Some(post) => post,
                    // 投稿よりも先に届いた削除だけを覚える。相手は、関わりのない投稿の削除も知らせてくる。
                    None if self.client.store.has_local_followers(sender.id).await? => {
                        self.reserve_post_id(object_uri, self.client.clock.now())
                            .await?
                    }
                    None => return Ok(()),
                };
                self.instance.receive_deleted_post(sender.id, post).await?;
            }
            "Follow" => {
                let Some(followee) = self.client.find_local_account(object_uri).await? else {
                    return Ok(());
                };
                let follow = ReceivedActivity::Follow {
                    follower: sender.id,
                    followee: followee.id,
                };
                if store.save_activity(id, &follow).await? {
                    store.save_follow_uri(sender.id, followee.id, id).await?;
                    self.instance.receive_follow(sender.id, followee.id).await?;
                }
            }
            answer @ ("Accept" | "Reject") => {
                if let Some(id) = self.client.local_id(object_uri, "follows") {
                    let id = FollowId::from_i64(id);
                    if answer == "Accept" {
                        self.instance.receive_accept(id, sender.id).await?;
                    } else {
                        self.instance.receive_reject(id, sender.id).await?;
                    }
                }
            }
            "Like" | "EmojiReact" => {
                let Some(post) = self.find_post_id(object_uri).await? else {
                    return Ok(());
                };
                let emoji = activity["_misskey_reaction"]
                    .as_str()
                    .or_else(|| activity["content"].as_str())
                    .and_then(Emoji::parse);
                let reaction = ReceivedActivity::Reaction {
                    account: sender.id,
                    post,
                    emoji: emoji.clone(),
                };
                if store.save_activity(id, &reaction).await? {
                    self.instance
                        .receive_reaction(sender.id, post, emoji)
                        .await?;
                }
            }
            "Announce" => {
                if let Some(post) = self.find_post_id(object_uri).await? {
                    let boost = ReceivedActivity::Boost {
                        account: sender.id,
                        post,
                    };
                    if !store.save_activity(id, &boost).await?
                        || self.instance.receive_boost(sender.id, post).await?
                    {
                        return Ok(());
                    }
                }
                if self.client.store.has_local_followers(sender.id).await? {
                    let boost = ReceivedBoost {
                        account: sender.id.as_i64(),
                        activity: id.to_owned(),
                    };
                    self.enqueue(object_uri, None, Some(boost)).await?;
                }
            }
            "Undo" => {
                if !is_own(object_uri) {
                    return Err(FORGED);
                }
                match store.cancel_activity(object_uri, sender.id).await? {
                    Some(ReceivedActivity::Follow { follower, followee }) => {
                        // 取り消しが遅れて届くまでの間にフォローし直していれば、新しいフォローは残す
                        let current = store.find_follow_uri(follower, followee).await?;
                        if current.as_deref() == Some(object_uri) {
                            self.instance.receive_unfollow(follower, followee).await?;
                        }
                    }
                    Some(ReceivedActivity::Reaction {
                        account,
                        post,
                        emoji,
                    }) => {
                        self.instance
                            .receive_cancelled_reaction(account, post, emoji.as_ref())
                            .await?;
                    }
                    Some(ReceivedActivity::Boost { account, post }) => {
                        self.instance.receive_cancelled_boost(account, post).await?;
                    }
                    None => {}
                }
            }
            "Block" => {
                // 相手は、互いのフォローがもう外れていることを、ほかの方法では知らせない
                if let Some(blocked) = self.client.find_local_account(object_uri).await? {
                    self.instance
                        .receive_unfollow(sender.id, blocked.id)
                        .await?;
                    let follow = self.client.store.find_follow(blocked.id, sender.id).await?;
                    if let Some(follow) = follow {
                        self.instance.receive_reject(follow.id, sender.id).await?;
                    }
                }
            }
            kind => tracing::debug!(id, kind, "ignored an activity"),
        }
        Ok(())
    }

    /// 他のサーバーの文書から投稿を読み取る。受け取らない種類の投稿なら `None` を返す。
    async fn read_note(
        &self,
        note: &Value,
        author: &KnownActor,
    ) -> Result<Option<ReceivedPost>, PeerError> {
        let kind = note["type"].as_str().unwrap_or_default();
        if !matches!(
            kind,
            "Note" | "Question" | "Article" | "Page" | "Image" | "Audio" | "Video" | "Event"
        ) {
            return Ok(None);
        }
        let uri = note["id"].as_str().unwrap_or_default();
        let attributed_to = items(&note["attributedTo"]).first().and_then(uri_of);
        if !is_same_origin(uri, &author.actor.uri) || attributed_to != Some(&author.actor.uri) {
            return Err(PeerError::Unacceptable(
                "the note does not belong to the author",
            ));
        }

        let is_addressed = |field: &str, is_match: &dyn Fn(&str) -> bool| {
            items(&note[field]).iter().filter_map(uri_of).any(is_match)
        };
        let is_public = |uri: &str| matches!(uri, PUBLIC | "as:Public" | "Public");
        let is_followers = |uri: &str| Some(uri) == author.actor.followers.as_deref();
        let visibility = if is_addressed("to", &is_public) {
            Visibility::Public
        } else if is_addressed("cc", &is_public) {
            Visibility::Unlisted
        } else if is_addressed("to", &is_followers) || is_addressed("cc", &is_followers) {
            Visibility::Followers
        } else {
            // 相手が選んだ範囲より広く見せないように、ドメインで表せない公開範囲の投稿は受け取らない
            tracing::debug!(uri, "ignored a note with an unsupported audience");
            return Ok(None);
        };

        struct Mentioned {
            id: AccountId,
            uri: String,
            page: Option<WebUrl>,
        }
        let mut mentioned = Vec::new();
        let tags = items(&note["tag"]).iter();
        let mentioned_uris = tags
            .filter(|tag| tag["type"] == "Mention")
            .filter_map(|tag| tag["href"].as_str());
        for uri in mentioned_uris.take(MAX_MENTIONS) {
            let account = match self.client.find_local_account(uri).await? {
                Some(account) => Some(account),
                None => match self.client.federation_store.find_account_id(uri).await? {
                    Some(id) => self.client.store.find_account(id).await?,
                    None => None,
                },
            };
            if let Some(account) = account {
                mentioned.push(Mentioned {
                    id: account.id,
                    uri: uri.to_owned(),
                    page: account.origin_url,
                });
            }
        }
        let has_title = !matches!(kind, "Note" | "Question");
        let body = match note["name"].as_str().filter(|_| has_title) {
            // 題名のある投稿は、本文が長いか動画などなので、題名だけを見せ、続きは元のページで見てもらう
            Some(title) => {
                let title = title.chars().filter(|c| !c.is_control());
                RichText::new(title.take(MAX_TITLE_CHARS).collect(), Vec::new())
            }
            None => crate::html::parse(note["content"].as_str().unwrap_or_default(), |href| {
                let is_linked = |mentioned: &&Mentioned| {
                    mentioned.uri == href
                        || mentioned.page.as_ref().map(|page| page.as_str()) == Some(href)
                };
                mentioned.iter().find(is_linked).map(|found| found.id)
            }),
        };
        let mut mentions: Vec<AccountId> = mentioned.iter().map(|found| found.id).collect();
        mentions.sort_unstable();
        mentions.dedup();
        mentions.retain(|id| *id != author.id);

        let attachments = items(&note["attachment"]).iter().filter_map(|file| {
            let media_type = file["mediaType"]
                .as_str()
                .or_else(|| items(&file["url"]).first()?["mediaType"].as_str())
                .unwrap_or_default();
            let kind = match (media_type.split('/').next(), file["type"].as_str()) {
                (Some("image"), _) | (_, Some("Image")) => AttachmentKind::Image,
                (Some("video"), _) | (_, Some("Video")) => AttachmentKind::Video,
                (Some("audio"), _) | (_, Some("Audio")) => AttachmentKind::Audio,
                _ => AttachmentKind::Other,
            };
            let description = file["name"].as_str().unwrap_or_default().chars();
            Some(Attachment::Remote {
                url: file_url(file)?,
                kind,
                description: description
                    .filter(|c| *c == '\n' || !c.is_control())
                    .take(MAX_DESCRIPTION_CHARS)
                    .collect(),
            })
        });
        let quote_fields = ["quote", "quoteUri", "quoteUrl", "_misskey_quote"];

        let now = self.client.clock.now();
        let published_at = note["published"]
            .as_str()
            .and_then(|time| time.parse::<jiff::Timestamp>().ok())
            .and_then(|time| SystemTime::try_from(time).ok())
            .map_or(now, |time| time.clamp(UNIX_EPOCH, now));
        let parent =
            uri_of(&note["inReplyTo"]).and_then(|uri| match self.client.local_id(uri, "posts") {
                Some(id) => Some(Parent::Local(PostId::from_i64(id))),
                None => parse_remote_uri(uri).map(|_| Parent::Remote(uri.to_owned())),
            });
        Ok(Some(ReceivedPost {
            uri: uri.to_owned(),
            author: author.id,
            body,
            visibility,
            mentions,
            attachments: attachments.take(MAX_ATTACHMENTS).collect(),
            is_partial: kind != "Note" || quote_fields.iter().any(|field| !note[*field].is_null()),
            published_at,
            parent,
            origin_url: page_url(note, uri),
        }))
    }

    async fn find_post_id(&self, uri: &str) -> Result<Option<PostId>, Failure> {
        match self.client.local_id(uri, "posts") {
            Some(id) => Ok(Some(PostId::from_i64(id))),
            None => self.client.federation_store.find_post_id(uri).await,
        }
    }

    /// 他のサーバーにあり、まだ保存していない返信元の URI
    async fn find_missing_parent<'a>(
        &self,
        post: &'a ReceivedPost,
    ) -> Result<Option<&'a str>, PeerError> {
        let Some(Parent::Remote(uri)) = &post.parent else {
            return Ok(None);
        };
        let is_saved = match self.client.federation_store.find_post_id(uri).await? {
            Some(id) => self.client.store.find_post(id, None).await?.is_some(),
            None => false,
        };
        Ok((!is_saved).then_some(uri))
    }

    /// 投稿と返信元に、このサーバーでの ID を付ける
    async fn identify(&self, post: ReceivedPost) -> Result<Post, PeerError> {
        let in_reply_to = match post.parent {
            None => None,
            Some(Parent::Local(id)) => Some(id),
            Some(Parent::Remote(uri)) => {
                // 取得できなかった返信元の時刻は分からないので、返信より少し前とみなす
                let before = post.published_at - Duration::from_secs(1);
                Some(self.reserve_post_id(&uri, before).await?)
            }
        };
        Ok(Post {
            id: self.reserve_post_id(&post.uri, post.published_at).await?,
            author: post.author,
            body: post.body,
            visibility: post.visibility,
            in_reply_to,
            mentions: post.mentions,
            attachments: post.attachments,
            is_partial: post.is_partial,
            published_at: post.published_at,
            origin_url: post.origin_url,
        })
    }

    async fn reserve_post_id(
        &self,
        uri: &str,
        mut published_at: SystemTime,
    ) -> Result<PostId, PeerError> {
        loop {
            let candidate = PostId::new(published_at, &*self.client.random);
            // 同じ時刻の ID を使い切られていても、空いている ID に必ずたどり着くようにする
            published_at += Duration::from_millis(1);
            let store = &self.client.federation_store;
            if let Some(id) = store.reserve_post_id(uri, candidate).await? {
                return Ok(id);
            }
        }
    }

    async fn enqueue(
        &self,
        uri: &str,
        note: Option<&Value>,
        boost: Option<ReceivedBoost>,
    ) -> Result<(), PeerError> {
        let key = boost.as_ref().map_or(uri, |boost| &boost.activity);
        let unique_key = Some(format!("activitypub_receive_post:{key}"));
        let job = ReceivePost {
            uri: uri.to_owned(),
            note: note.cloned(),
            boost,
        };
        let job = NewJob {
            max_attempts: 5,
            timeout: FETCH_TIMEOUT + Duration::from_secs(30),
            unique_key,
            ..NewJob::new(Json(job)).map_err(Failure::new)?
        };
        Ok(self.jobs.enqueue(job).await.map_err(Failure::new)?)
    }
}

/// 他のサーバーの文書から読み取った投稿
struct ReceivedPost {
    uri: String,
    author: AccountId,
    body: RichText,
    visibility: Visibility,
    mentions: Vec<AccountId>,
    attachments: Vec<Attachment>,
    is_partial: bool,
    published_at: SystemTime,
    parent: Option<Parent>,
    origin_url: Option<WebUrl>,
}

enum Parent {
    Local(PostId),
    /// 他のサーバーの投稿の URI
    Remote(String),
}

/// 投稿を、まだ保存していない返信元と一緒に保存する
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct ReceivePost {
    uri: String,
    /// 投稿者が届けた文書。なければ `uri` から取得する。
    note: Option<Value>,
    /// 投稿者から届いたのではなく、ブーストで知ったとき
    boost: Option<ReceivedBoost>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ReceivedBoost {
    account: i64,
    /// アクティビティの URI
    activity: String,
}

impl Job for ReceivePost {
    const QUEUE_NAME: &'static str = "activitypub_receive_post";
    type Context = Server;

    async fn call(self, server: Server, attempt: &dyn Attempt) -> Result<(), JobFailure> {
        let deadline = tokio::time::Instant::now() + FETCH_TIMEOUT;
        let client = &server.client;
        let store = &client.federation_store;
        let read = async |uri: &str, note: Option<Value>| {
            let note = match note {
                Some(note) => note,
                None => client.fetch(uri).await?,
            };
            let author = items(&note["attributedTo"]).first().and_then(uri_of);
            let author = author.ok_or(PeerError::Unacceptable("the note has no author"))?;
            let known = match store.find_account_id(author).await? {
                Some(id) => {
                    let actor = store.find_actor(id).await?;
                    actor.map(|actor| KnownActor { id, actor })
                }
                None => None,
            };
            let author = match known {
                Some(known) => known,
                None => {
                    client
                        .save_actor(&client.fetch(author).await?, None)
                        .await?
                }
            };
            server.read_note(&note, &author).await
        };
        let received = async {
            let first = tokio::time::timeout_at(deadline, read(&self.uri, self.note)).await;
            let Some(first) = first.map_err(Failure::new)?? else {
                return Ok(());
            };
            let mut thread = vec![first];
            while thread.len() <= MAX_FETCHED_ANCESTORS
                && let Some(last) = thread.last()
                && let Some(uri) = server.find_missing_parent(last).await?
            {
                match tokio::time::timeout_at(deadline, read(uri, None)).await {
                    Ok(Ok(Some(parent))) if parent.uri == uri => thread.push(parent),
                    Ok(Err(PeerError::Failed(failure)))
                        if attempt.number() < MAX_FETCH_ATTEMPTS =>
                    {
                        return Err(failure.into());
                    }
                    // 消されたか、見せてもらえないか、届かない返信元は、ないものとして扱う
                    _ => break,
                }
            }
            // ID は、それぞれの投稿の時刻から作る。保存は、返信元が関わりのある投稿だと分かるように、返信を先にする。
            for post in &thread {
                server.reserve_post_id(&post.uri, post.published_at).await?;
            }
            let mut boost = self.boost;
            for post in thread {
                let post = server.identify(post).await?;
                let Some(boost) = boost.take() else {
                    server.instance.receive_post(&post).await?;
                    continue;
                };
                let account = AccountId::from_i64(boost.account);
                let activity = ReceivedActivity::Boost {
                    account,
                    post: post.id,
                };
                if store.save_activity(&boost.activity, &activity).await? {
                    server.instance.receive_boosted_post(account, &post).await?;
                }
            }
            Ok(())
        };
        match received.await {
            Ok(()) => Ok(()),
            // 知らされた投稿が消されているか見せてもらえないのは、よくあることなので、失敗にしない
            Err(PeerError::Gone | PeerError::Blocked) => Ok(()),
            Err(PeerError::Unacceptable(reason)) => {
                tracing::debug!(uri = self.uri, reason, "cannot use the post");
                Ok(())
            }
            Err(PeerError::Failed(failure)) => Err(failure.into()),
        }
    }
}
