use std::collections::{BTreeSet, HashMap};

use axum::http::StatusCode;
use carabiner_domain::{
    Account, AccountId, Attachment, Avatar, Emoji, Event, Failure, Follow, MediaFormat, PostId,
    PostView, RichText, SpanKind, StoredMedia, Visibility,
};
use carabiner_job_queue::{Attempt, Job, JobFailure, Json, NewJob};
use serde_json::{Value, json};

use crate::client::{Content, PeerError};
use crate::html::MentionLink;
use crate::signature::sha256_base64;
use crate::{BoxFuture, PUBLIC, Server, Signer};

const CONTEXT: &str = "https://www.w3.org/ns/activitystreams";

/// 一つの inbox にアクティビティを送る
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Deliver {
    sender: i64,
    inbox: String,
    activity: String,
    condition: Condition,
}

/// 送る直前に、まだ伝えるべき内容かを確かめる条件
///
/// 再試行を待つ間に取り消したりやり直したりすると、古いアクティビティが相手の新しい状態を壊すことがある。
/// `id` は、伝える時点で残っているはずのものの ID である。
#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum Condition {
    /// 削除と取り消しは、いつでも伝える。伝えないと、相手に残ったものを消す方法がなくなる。
    Always,
    /// アクティビティの `object` が、今のプロフィールと同じ
    ProfileIsCurrent,
    PostExists {
        id: i64,
    },
    Follow {
        follower: i64,
        followee: i64,
        /// フォローが残っていないことを伝えるなら `None`
        id: Option<i64>,
    },
    Reaction {
        account: i64,
        post: i64,
        emoji: Option<String>,
        id: i64,
    },
    Boost {
        account: i64,
        post: i64,
        id: i64,
    },
}

impl Job for Deliver {
    const QUEUE_NAME: &'static str = "activitypub_deliver";
    type Context = Server;

    async fn call(self, server: Server, _: &dyn Attempt) -> Result<(), JobFailure> {
        let store = &server.client.store;
        let sender = AccountId::from_i64(self.sender);
        // 削除したアカウントは見つからないが、削除そのものは伝える
        let account = store.find_account(sender).await?;
        let is_removal = matches!(
            self.condition,
            Condition::Always | Condition::Follow { id: None, .. }
        );
        // 凍結したアカウントのことは伝えないが、消したものは凍結したあとも相手に残さない
        if !is_removal && account.as_ref().is_some_and(|account| account.suspended) {
            return Ok(());
        }
        let is_current = match self.condition {
            Condition::Always => true,
            Condition::ProfileIsCurrent => match &account {
                Some(account) => {
                    let activity: Value = serde_json::from_str(&self.activity)?;
                    activity["object"] == server.actor_document(account).await?
                }
                None => false,
            },
            Condition::PostExists { id } => {
                let post = store.find_post(PostId::from_i64(id), None).await?;
                post.is_some()
            }
            Condition::Follow {
                follower,
                followee,
                id,
            } => {
                let follower = AccountId::from_i64(follower);
                let found = store.find_follow(follower, AccountId::from_i64(followee));
                found.await?.map(|follow| follow.id.as_i64()) == id
            }
            Condition::Reaction {
                account,
                post,
                emoji,
                id,
            } => {
                let account = AccountId::from_i64(account);
                let emoji = emoji.as_deref().and_then(Emoji::parse);
                let found = store.find_reaction(account, PostId::from_i64(post), emoji.as_ref());
                found.await?.map(|reaction| reaction.id.as_i64()) == Some(id)
            }
            Condition::Boost { account, post, id } => {
                let account = AccountId::from_i64(account);
                let found = store.find_boost(account, PostId::from_i64(post));
                found.await?.map(|boost| boost.id.as_i64()) == Some(id)
            }
        };
        if !is_current {
            return Ok(());
        }

        let content = Content::Deliver {
            activity: &self.activity,
        };
        let response = match server
            .client
            .send(Signer::Account(sender), &self.inbox, content)
            .await
        {
            Ok(response) => response,
            Err(PeerError::Failed(failure)) => return Err(failure.into()),
            Err(PeerError::Gone | PeerError::Blocked) => return Ok(()),
            Err(PeerError::Unacceptable(reason)) => {
                return Err(JobFailure::Abort {
                    cause: reason.into(),
                });
            }
        };
        if response.status.is_success() {
            return Ok(());
        }
        let cause = format!("{} returned {}", self.inbox, response.status).into();
        // 署名の鍵を一時的に取得できなかった相手は、400 か 401 を返す
        let is_temporary = response.status.is_server_error()
            || matches!(
                response.status,
                StatusCode::BAD_REQUEST
                    | StatusCode::UNAUTHORIZED
                    | StatusCode::REQUEST_TIMEOUT
                    | StatusCode::TOO_MANY_REQUESTS
            );
        Err(if is_temporary {
            JobFailure::Retry { after: None, cause }
        } else {
            JobFailure::Abort { cause }
        })
    }
}

impl carabiner_domain::port::Federation for Server {
    fn announce(&self, event: Event) -> BoxFuture<'_, Result<(), Failure>> {
        Box::pin(async move {
            let store = &self.client.store;
            let federation_store = &self.client.federation_store;
            match event {
                Event::PostPublished(id) => {
                    let Some(view) = store.find_post(id, None).await? else {
                        return Ok(());
                    };
                    let author = view.post.author;
                    let inboxes = self.audience(author, &view.post.mentions).await?;
                    if inboxes.is_empty() {
                        return Ok(());
                    }
                    let activity = self.create_document(&view).await?;
                    let condition = Condition::PostExists { id: id.as_i64() };
                    self.deliver(author, inboxes, &activity, condition).await
                }
                Event::PostDeleted {
                    id,
                    author,
                    involved,
                } => {
                    let inboxes = self.audience(author, &involved).await?;
                    let uri = self.post_uri(id).await?;
                    let activity = json!({
                        "@context": CONTEXT,
                        "id": format!("{uri}#delete"),
                        "type": "Delete",
                        "actor": self.client.account_uri(author),
                        "object": { "id": uri, "type": "Tombstone" },
                        "to": [PUBLIC],
                    });
                    self.deliver(author, inboxes, &activity, Condition::Always)
                        .await
                }
                Event::FollowRequested(follow) | Event::FollowCancelled(follow) => {
                    let found = federation_store.find_actor(follow.followee).await?;
                    let Some(followee) = found else {
                        return Ok(());
                    };
                    let is_cancelled = matches!(event, Event::FollowCancelled(_));
                    let mut activity = self.follow_document(&follow, &followee.uri);
                    if is_cancelled {
                        activity = self.undo_document(follow.follower, &activity);
                    }
                    let condition = Condition::Follow {
                        follower: follow.follower.as_i64(),
                        followee: follow.followee.as_i64(),
                        id: (!is_cancelled).then_some(follow.id.as_i64()),
                    };
                    self.deliver(follow.follower, [followee.inbox], &activity, condition)
                        .await
                }
                Event::FollowAccepted(follow) | Event::FollowRejected(follow) => {
                    let Follow {
                        follower, followee, ..
                    } = follow;
                    let uri = federation_store.find_follow_uri(follower, followee).await?;
                    let actor = federation_store.find_actor(follower).await?;
                    let (Some(uri), Some(actor)) = (uri, actor) else {
                        return Ok(());
                    };
                    let is_accepted = matches!(event, Event::FollowAccepted(_));
                    let kind = if is_accepted { "Accept" } else { "Reject" };
                    let sender = self.client.account_uri(followee);
                    let activity = json!({
                        "@context": CONTEXT,
                        "id": derived_id(&sender, kind, &uri),
                        "type": kind,
                        "actor": sender,
                        "object": {
                            "id": uri,
                            "type": "Follow",
                            "actor": actor.uri,
                            "object": sender,
                        },
                        "to": [actor.uri],
                    });
                    let condition = Condition::Follow {
                        follower: follower.as_i64(),
                        followee: followee.as_i64(),
                        id: is_accepted.then_some(follow.id.as_i64()),
                    };
                    self.deliver(followee, [actor.inbox], &activity, condition)
                        .await
                }
                Event::Reacted(ref reaction) | Event::ReactionCancelled(ref reaction) => {
                    let Some(view) = store.find_post(reaction.post, None).await? else {
                        return Ok(());
                    };
                    let found = federation_store.find_actor(view.post.author).await?;
                    let Some(author) = found else {
                        return Ok(());
                    };
                    let is_cancelled = matches!(event, Event::ReactionCancelled(_));
                    let sender = self.client.account_uri(reaction.account);
                    let emoji = reaction.emoji.as_ref().map(Emoji::as_str);
                    let mut activity = json!({
                        "@context": CONTEXT,
                        "id": format!("{sender}#reactions/{}", reaction.id.as_i64()),
                        "type": "Like",
                        "actor": sender,
                        "object": self.post_uri(reaction.post).await?,
                        "to": [author.uri],
                    });
                    if let Some(emoji) = emoji {
                        // 絵文字に対応していないサーバーは、いいねとして扱う
                        activity["content"] = emoji.into();
                        activity["_misskey_reaction"] = emoji.into();
                    }
                    let condition = if is_cancelled {
                        activity = self.undo_document(reaction.account, &activity);
                        Condition::Always
                    } else {
                        Condition::Reaction {
                            account: reaction.account.as_i64(),
                            post: reaction.post.as_i64(),
                            emoji: emoji.map(str::to_owned),
                            id: reaction.id.as_i64(),
                        }
                    };
                    self.deliver(reaction.account, [author.inbox], &activity, condition)
                        .await
                }
                Event::Boosted(boost) | Event::BoostCancelled(boost) => {
                    let Some(view) = store.find_post(boost.post, None).await? else {
                        return Ok(());
                    };
                    let inboxes = self.audience(boost.account, &[view.post.author]).await?;
                    let is_cancelled = matches!(event, Event::BoostCancelled(_));
                    let sender = self.client.account_uri(boost.account);
                    let (to, mut cc) = addresses(view.post.visibility, &sender);
                    if let Some(author) = federation_store.find_actor(view.post.author).await? {
                        cc.push(author.uri);
                    }
                    let mut activity = json!({
                        "@context": CONTEXT,
                        "id": format!("{sender}#boosts/{}", boost.id.as_i64()),
                        "type": "Announce",
                        "actor": sender,
                        "object": self.post_uri(boost.post).await?,
                        "to": to,
                        "cc": cc,
                    });
                    let condition = if is_cancelled {
                        activity = self.undo_document(boost.account, &activity);
                        Condition::Always
                    } else {
                        Condition::Boost {
                            account: boost.account.as_i64(),
                            post: boost.post.as_i64(),
                            id: boost.id.as_i64(),
                        }
                    };
                    self.deliver(boost.account, inboxes, &activity, condition)
                        .await
                }
                Event::ProfileUpdated(id) => {
                    let Some(account) = store.find_account(id).await? else {
                        return Ok(());
                    };
                    let now = self.client.clock.now();
                    let now = now.duration_since(std::time::UNIX_EPOCH);
                    let uri = self.client.account_uri(id);
                    let activity = json!({
                        "@context": CONTEXT,
                        "id": format!("{uri}#updates/{}", now.unwrap_or_default().as_millis()),
                        "type": "Update",
                        "actor": uri,
                        "object": self.actor_document(&account).await?,
                        "to": [PUBLIC],
                    });
                    let inboxes = self.audience(id, &[]).await?;
                    self.deliver(id, inboxes, &activity, Condition::ProfileIsCurrent)
                        .await
                }
                Event::AccountDeleted(id) => {
                    let uri = self.client.account_uri(id);
                    let activity = json!({
                        "@context": CONTEXT,
                        "id": format!("{uri}#delete"),
                        "type": "Delete",
                        "actor": uri,
                        "object": uri,
                        "to": [PUBLIC],
                    });
                    let inboxes = federation_store.related_inboxes(id).await?;
                    self.deliver(id, inboxes, &activity, Condition::Always)
                        .await?;
                    let purged = self.instance.purge_account(id).await;
                    purged.map_err(|error| match error {
                        carabiner_domain::Error::Rejected(rejection) => Failure::new(rejection),
                        carabiner_domain::Error::Failed(failure) => failure,
                    })
                }
            }
        })
    }
}

impl Server {
    /// `account` のフォロワーと、`others` のうち他のサーバーのアカウントに届く inbox
    async fn audience(
        &self,
        account: AccountId,
        others: &[AccountId],
    ) -> Result<BTreeSet<String>, Failure> {
        let store = &self.client.federation_store;
        let mut inboxes = BTreeSet::from_iter(store.follower_inboxes(account).await?);
        for other in others {
            if let Some(actor) = store.find_actor(*other).await? {
                inboxes.insert(actor.shared_inbox.unwrap_or(actor.inbox));
            }
        }
        Ok(inboxes)
    }

    async fn deliver(
        &self,
        sender: AccountId,
        inboxes: impl IntoIterator<Item = String>,
        activity: &Value,
        condition: Condition,
    ) -> Result<(), Failure> {
        let mut inboxes = inboxes.into_iter().peekable();
        if inboxes.peek().is_some() {
            // まだ鍵がなければ、ここで作っておく。配送は同時に実行するので、その中で作ると、同じ鍵をいくつも作ってしまう。
            self.client.signing_key(Signer::Account(sender)).await?;
        }
        let id = activity["id"].as_str().unwrap_or_default();
        for inbox in inboxes {
            // 索引に入れられる長さに収まるように、ハッシュ値にする
            let unique_key = Some(format!(
                "activitypub_deliver:{}",
                sha256_base64(format!("{id} {inbox}").as_bytes())
            ));
            let job = Deliver {
                sender: sender.as_i64(),
                inbox,
                activity: activity.to_string(),
                condition: condition.clone(),
            };
            let job = NewJob {
                unique_key,
                ..NewJob::new(Json(job)).map_err(Failure::new)?
            };
            self.jobs.enqueue(job).await.map_err(Failure::new)?;
        }
        Ok(())
    }

    /// 人が見るプロフィールのページ
    pub(crate) fn page_of(&self, account: &Account) -> String {
        match &account.origin_url {
            Some(page) => page.as_str().to_owned(),
            None => format!("{}/@{}", self.client.origin, account.handle.username),
        }
    }

    pub(crate) async fn actor_document(&self, account: &Account) -> Result<Value, Failure> {
        let uri = self.client.account_uri(account.id);
        let key = self.client.signing_key(Signer::Account(account.id)).await?;
        let name = if account.display_name.is_empty() {
            &account.handle.username
        } else {
            &account.display_name
        };
        let mut document = json!({
            "@context": [
                CONTEXT,
                "https://w3id.org/security/v1",
                { "manuallyApprovesFollowers": "as:manuallyApprovesFollowers" },
            ],
            "id": uri,
            "type": "Person",
            "preferredUsername": account.handle.username,
            "name": name,
            "summary": self.render(&account.bio).await?,
            "url": self.page_of(account),
            "inbox": format!("{uri}/inbox"),
            "outbox": format!("{uri}/outbox"),
            "followers": format!("{uri}/followers"),
            "endpoints": { "sharedInbox": format!("{}/inbox", self.client.origin) },
            "manuallyApprovesFollowers": account.approves_followers,
            "publicKey": key.public_document(&uri),
        });
        if let Some(Avatar::Stored(file)) = &account.avatar {
            document["icon"] = self.file_document("Image", file);
        }
        Ok(document)
    }

    fn file_document(&self, kind: &str, file: &StoredMedia) -> Value {
        let media_type = match file.format {
            MediaFormat::Jpeg => "image/jpeg",
            MediaFormat::Png => "image/png",
            MediaFormat::Gif => "image/gif",
            MediaFormat::WebP => "image/webp",
        };
        json!({
            "type": kind,
            "mediaType": media_type,
            "url": format!("{}/media/{}", self.client.origin, file.key.as_str()),
        })
    }

    /// 他のサーバーで表示する HTML にする
    async fn render(&self, body: &RichText) -> Result<String, Failure> {
        let mut links = HashMap::new();
        for span in body.spans() {
            if let SpanKind::Mention(id) = span.kind
                && let Some(account) = self.client.store.find_account(id).await?
            {
                let link = MentionLink {
                    href: self.page_of(&account),
                    username: account.handle.username,
                };
                links.insert(id, link);
            }
        }
        Ok(crate::html::render(body, &links))
    }

    pub(crate) fn follow_document(&self, follow: &Follow, followee_uri: &str) -> Value {
        json!({
            "@context": CONTEXT,
            "id": format!("{}/follows/{}", self.client.origin, follow.id.as_i64()),
            "type": "Follow",
            "actor": self.client.account_uri(follow.follower),
            "object": followee_uri,
            "to": [followee_uri],
        })
    }

    fn undo_document(&self, actor: AccountId, object: &Value) -> Value {
        let actor = self.client.account_uri(actor);
        json!({
            "@context": CONTEXT,
            "id": derived_id(&actor, "Undo", object["id"].as_str().unwrap_or_default()),
            "type": "Undo",
            "actor": actor,
            "object": object,
            "to": object["to"],
        })
    }

    pub(crate) async fn create_document(&self, view: &PostView) -> Result<Value, Failure> {
        let note = self.note_document(view).await?;
        Ok(json!({
            "@context": CONTEXT,
            "id": format!("{}/create", note["id"].as_str().unwrap_or_default()),
            "type": "Create",
            "actor": note["attributedTo"],
            "published": note["published"],
            "to": note["to"],
            "cc": note["cc"],
            "object": note,
        }))
    }

    /// このインスタンスの投稿を、`@context` のない Note にする
    pub(crate) async fn note_document(&self, view: &PostView) -> Result<Value, Failure> {
        let post = &view.post;
        let author = self.client.account_uri(post.author);
        let (to, mut cc) = addresses(post.visibility, &author);
        let mut tags = Vec::new();
        for id in &post.mentions {
            let Some(account) = self.client.store.find_account(*id).await? else {
                continue;
            };
            let uri = match self.client.federation_store.find_actor(*id).await? {
                Some(actor) => actor.uri,
                None => self.client.account_uri(*id),
            };
            let host = account.handle.host.as_ref().unwrap_or(self.client.host());
            tags.push(json!({
                "type": "Mention",
                "href": uri,
                "name": format!("@{}@{}", account.handle.username, host.as_str()),
            }));
            cc.push(uri);
        }
        let in_reply_to = match post.in_reply_to {
            Some(parent) => Some(self.post_uri(parent).await?),
            None => None,
        };
        let published = jiff::Timestamp::try_from(post.published_at).map_err(Failure::new)?;
        let attachments = post.attachments.iter().filter_map(|attachment| {
            let Attachment::Stored { file, description } = attachment else {
                return None;
            };
            let mut document = self.file_document("Document", file);
            if !description.is_empty() {
                document["name"] = description.as_str().into();
            }
            Some(document)
        });
        Ok(json!({
            "id": self.post_uri(post.id).await?,
            "type": "Note",
            "attributedTo": author,
            "content": self.render(&post.body).await?,
            "url": format!("{}/{}", self.page_of(&view.author), post.id.as_i64()),
            "published": published.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
            "inReplyTo": in_reply_to,
            "to": to,
            "cc": cc,
            "tag": tags,
            "attachment": attachments.collect::<Vec<Value>>(),
        }))
    }

    async fn post_uri(&self, id: PostId) -> Result<String, Failure> {
        let remote = self.client.federation_store.find_post_uri(id).await?;
        Ok(remote.unwrap_or_else(|| format!("{}/posts/{}", self.client.origin, id.as_i64())))
    }
}

/// `sender` が送る、この公開範囲のものの `to` と `cc`
fn addresses(visibility: Visibility, sender: &str) -> (Vec<String>, Vec<String>) {
    let followers = format!("{sender}/followers");
    match visibility {
        Visibility::Public => (vec![PUBLIC.to_owned()], vec![followers]),
        Visibility::Unlisted => (vec![followers], vec![PUBLIC.to_owned()]),
        Visibility::Followers => (vec![followers], Vec::new()),
    }
}

/// `about` について `sender` が送るアクティビティの、何度作っても変わらない ID
fn derived_id(sender: &str, kind: &str, about: &str) -> String {
    let kind = kind.to_ascii_lowercase();
    format!("{sender}#{kind}/{}", sha256_base64(about.as_bytes()))
}
