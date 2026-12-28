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
/// 題名と注意書きの長さの上限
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
            kind @ ("Create" | "Update") if object_uri != sender.actor.uri => {
                if !is_own(object_uri) {
                    return Err(FORGED);
                }
                if object.is_string() {
                    // 見知らぬ相手に、取得の手間をかけさせられないようにする
                    if self.client.store.has_local_followers(sender.id).await? {
                        self.enqueue(object_uri, None, None).await?;
                    }
                    return Ok(());
                }
                let Some(received) = self.read_note(object, sender).await? else {
                    return Ok(());
                };
                // 投稿よりも先に編集が届いたら、編集したあとの内容の投稿として扱う
                if kind == "Update" && self.instance.receive_edited_post(&received.post).await? {
                    return Ok(());
                }
                if !self.instance.is_relevant(&received.post).await? {
                    return Ok(());
                }
                if self.find_missing_parent(&received).await?.is_some() {
                    // ID を付けておくと、返信元を待つ間に届いた削除も覚えられる
                    self.reserve_post_id(&received.uri, received.post.published_at)
                        .await?;
                    self.enqueue(object_uri, Some(object), None).await?;
                } else {
                    let post = self.identify(received).await?;
                    self.instance.receive_post(&post).await?;
                }
            }
            "Update" => {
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
                self.perform(id, sender.id, &follow).await?;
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
                    emoji,
                };
                self.perform(id, sender.id, &reaction).await?;
            }
            "Announce" => {
                if let Some(post) = self.find_post_id(object_uri).await? {
                    let boost = ReceivedActivity::Boost {
                        account: sender.id,
                        post,
                    };
                    if self.perform(id, sender.id, &boost).await? {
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
                self.cancel(object_uri, sender.id).await?;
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

    /// `account` が、取り消せるアクティビティでしたことを保存する
    ///
    /// すでに取り消されていれば何もしない。まだ保存していない投稿のブーストなら、何もせずに `false` を返す。
    async fn perform(
        &self,
        uri: &str,
        account: AccountId,
        activity: &ReceivedActivity,
    ) -> Result<bool, PeerError> {
        let store = &self.client.federation_store;
        if !store.save_activity(uri, activity).await? {
            // 前に届いたときに、途中で止まっていることがある
            self.cancel(uri, account).await?;
            return Ok(true);
        }
        let is_done = match activity {
            ReceivedActivity::Follow { followee, .. } => {
                store.save_follow_uri(account, *followee, uri).await?;
                self.instance.receive_follow(account, *followee).await?;
                true
            }
            ReceivedActivity::Reaction { post, emoji, .. } => {
                self.instance
                    .receive_reaction(account, *post, emoji.clone())
                    .await?;
                true
            }
            ReceivedActivity::Boost { post, .. } => {
                self.instance.receive_boost(account, *post).await?
            }
        };
        // 相手は、直後の取り消しを同時に送ってくる。保存する前に取り消しの処理が終わっていれば、やり直す。
        if store.is_activity_cancelled(uri, account).await? {
            self.cancel(uri, account).await?;
        }
        Ok(is_done)
    }

    /// `account` のアクティビティを取り消す。まだ届いていなければ、届いても無視するようにする。
    async fn cancel(&self, uri: &str, account: AccountId) -> Result<(), PeerError> {
        let store = &self.client.federation_store;
        let now = self.client.clock.now();
        match store.cancel_activity(uri, account, now).await? {
            Some(ReceivedActivity::Follow { followee, .. }) => {
                // 取り消しが遅れて届くまでの間にフォローし直していれば、新しいフォローは残す
                let current = store.find_follow_uri(account, followee).await?;
                if current.as_deref() == Some(uri) {
                    self.instance.receive_unfollow(account, followee).await?;
                }
            }
            Some(ReceivedActivity::Reaction { post, emoji, .. }) => {
                self.instance
                    .receive_cancelled_reaction(account, post, emoji.as_ref())
                    .await?;
            }
            Some(ReceivedActivity::Boost { post, .. }) => {
                self.instance.receive_cancelled_boost(account, post).await?;
            }
            None => {}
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
            Visibility::Direct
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
        // 特定の相手だけに届ける投稿では、メンションせずに宛先に入れるだけのサーバーもある
        let addressed_uris = ["to", "cc"]
            .into_iter()
            .filter(|_| visibility == Visibility::Direct)
            .flat_map(|field| items(&note[field]))
            .filter_map(uri_of);
        let mentioned_uris = mentioned_uris.chain(addressed_uris);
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
        let read_time = |field: &str| {
            let time = note[field].as_str()?.parse::<jiff::Timestamp>().ok()?;
            SystemTime::try_from(time).ok()
        };
        let published = read_time("published").unwrap_or(now);
        // 相手の時計は進んでいることがあるので、編集かどうかは、時刻を今までに収める前に比べる
        let edited = read_time("updated").filter(|time| *time > published);
        let published_at = published.clamp(UNIX_EPOCH, now);
        // 題名のある投稿の `summary` は、注意書きではなく要約である
        let summary = note["summary"].as_str().filter(|_| !has_title);
        let summary = crate::html::parse(summary.unwrap_or_default(), |_| None);
        let summary = summary.text().replace('\n', " ");
        let is_warned = !summary.is_empty() || note["sensitive"] == true;
        let known_id = self.client.federation_store.find_post_id(uri).await?;
        let parent = uri_of(&note["inReplyTo"]);
        let in_reply_to = match parent {
            Some(parent) => self.find_post_id(parent).await?,
            None => None,
        };
        let remote_parent = parent
            .filter(|uri| self.client.local_id(uri, "posts").is_none())
            .filter(|uri| parse_remote_uri(uri).is_some());
        Ok(Some(ReceivedPost {
            uri: uri.to_owned(),
            remote_parent: remote_parent.map(str::to_owned),
            post: Post {
                id: known_id.unwrap_or_else(|| PostId::new(published_at, &*self.client.random)),
                author: author.id,
                warning: is_warned.then(|| summary.chars().take(MAX_TITLE_CHARS).collect()),
                body,
                visibility,
                in_reply_to,
                mentions,
                attachments: attachments.take(MAX_ATTACHMENTS).collect(),
                is_partial: kind != "Note"
                    || quote_fields.iter().any(|field| !note[*field].is_null()),
                published_at,
                edited_at: edited.map(|time| time.clamp(UNIX_EPOCH, now)),
                origin_url: page_url(note, uri),
            },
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
        received: &'a ReceivedPost,
    ) -> Result<Option<&'a str>, PeerError> {
        let Some(uri) = &received.remote_parent else {
            return Ok(None);
        };
        let is_saved = match self.client.federation_store.find_post_id(uri).await? {
            Some(id) => self.client.store.find_post(id, None).await?.is_some(),
            None => false,
        };
        Ok((!is_saved).then_some(uri))
    }

    /// 投稿と返信元に、このサーバーでの ID を付ける
    async fn identify(&self, received: ReceivedPost) -> Result<Post, PeerError> {
        let mut post = received.post;
        post.id = self
            .reserve_post_id(&received.uri, post.published_at)
            .await?;
        if let Some(uri) = received.remote_parent {
            // 取得できなかった返信元の時刻は分からないので、返信より少し前とみなす
            let before = post.published_at - Duration::from_secs(1);
            post.in_reply_to = Some(self.reserve_post_id(&uri, before).await?);
        }
        Ok(post)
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
        // 編集は、編集する前の投稿が返信元を待っていても、別に受け取る
        let updated = note.and_then(|note| note["updated"].as_str());
        let updated = updated.unwrap_or_default();
        let unique_key = Some(format!("activitypub_receive_post:{key}:{updated}"));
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
    /// 他のサーバーにある返信元の URI
    remote_parent: Option<String>,
    /// まだ ID を付けていない投稿では `id` は仮のもので、ID を付けていない返信元は `in_reply_to` に入れない
    post: Post,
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
            if self.boost.is_none() && !server.instance.is_relevant(&first.post).await? {
                return Ok(());
            }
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
            for received in &thread {
                let published_at = received.post.published_at;
                server.reserve_post_id(&received.uri, published_at).await?;
            }
            let mut boost = self.boost;
            for received in thread {
                let post = server.identify(received).await?;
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
                    server.perform(&boost.activity, account, &activity).await?;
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
