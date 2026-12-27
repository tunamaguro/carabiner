use axum::http::StatusCode;
use carabiner_domain::{AccountId, Event, Failure, Follow, FollowId, PostView, SpanKind};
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

/// 送る直前に確かめる条件
///
/// 再試行を待つ間にフォローし直すと、古いアクティビティが新しいフォローを壊すことがある。
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum Condition {
    Always,
    FollowExists { id: i64 },
    NoFollowExists { follower: i64, followee: i64 },
}

impl Job for Deliver {
    const QUEUE_NAME: &'static str = "activitypub_deliver";
    type Context = Server;

    async fn call(self, server: Server, _: &dyn Attempt) -> Result<(), JobFailure> {
        let store = &server.client.store;
        let is_current = match self.condition {
            Condition::Always => true,
            Condition::FollowExists { id } => store
                .find_follow_by_id(FollowId::from_i64(id))
                .await?
                .is_some(),
            Condition::NoFollowExists { follower, followee } => {
                let follower = AccountId::from_i64(follower);
                let followee = AccountId::from_i64(followee);
                store.find_follow(follower, followee).await?.is_none()
            }
        };
        if !is_current {
            return Ok(());
        }

        let signer = Signer::Account(AccountId::from_i64(self.sender));
        let content = Content::Deliver {
            activity: &self.activity,
        };
        let response = match server.client.send(signer, &self.inbox, content).await {
            Ok(response) => response,
            Err(PeerError::Failed(failure)) => return Err(failure.into()),
            Err(PeerError::Gone) => return Ok(()),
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
            match event {
                Event::PostPublished(id) => {
                    let Some(view) = self.client.store.find_post(id, None).await? else {
                        return Ok(());
                    };
                    let store = &self.client.federation_store;
                    let mut inboxes: std::collections::BTreeSet<String> = store
                        .follower_inboxes(view.post.author)
                        .await?
                        .into_iter()
                        .collect();
                    for mentioned in &view.post.mentions {
                        if let Some(actor) = store.find_actor(*mentioned).await? {
                            inboxes.insert(actor.shared_inbox.unwrap_or(actor.inbox));
                        }
                    }
                    if inboxes.is_empty() {
                        return Ok(());
                    }
                    let activity = self.create_document(&view).await?;
                    for inbox in inboxes {
                        self.enqueue_delivery(
                            view.post.author,
                            inbox,
                            &activity,
                            Condition::Always,
                        )
                        .await?;
                    }
                    Ok(())
                }
                Event::FollowRequested(follow) | Event::FollowCancelled(follow) => {
                    let store = &self.client.federation_store;
                    let Some(followee) = store.find_actor(follow.followee).await? else {
                        return Ok(());
                    };
                    let mut activity = self.follow_document(&follow, &followee.uri);
                    let mut condition = Condition::FollowExists {
                        id: follow.id.as_i64(),
                    };
                    if matches!(event, Event::FollowCancelled(_)) {
                        activity = self.response_document("Undo", follow.follower, &activity);
                        condition = Condition::NoFollowExists {
                            follower: follow.follower.as_i64(),
                            followee: follow.followee.as_i64(),
                        };
                    }
                    self.enqueue_delivery(follow.follower, followee.inbox, &activity, condition)
                        .await
                }
                Event::FollowAccepted(follow) | Event::FollowRejected(follow) => {
                    let store = &self.client.federation_store;
                    let Some(follower) = store.find_actor(follow.follower).await? else {
                        return Ok(());
                    };
                    let Some(uri) = store
                        .find_follow_uri(follow.follower, follow.followee)
                        .await?
                    else {
                        return Ok(());
                    };
                    let request = json!({
                        "id": uri,
                        "type": "Follow",
                        "actor": follower.uri,
                        "object": self.client.account_uri(follow.followee),
                    });
                    let (answer, condition) = match event {
                        Event::FollowRejected(_) => (
                            "Reject",
                            Condition::NoFollowExists {
                                follower: follow.follower.as_i64(),
                                followee: follow.followee.as_i64(),
                            },
                        ),
                        _ => (
                            "Accept",
                            Condition::FollowExists {
                                id: follow.id.as_i64(),
                            },
                        ),
                    };
                    let activity = self.response_document(answer, follow.followee, &request);
                    self.enqueue_delivery(follow.followee, follower.inbox, &activity, condition)
                        .await
                }
            }
        })
    }
}

impl Server {
    async fn enqueue_delivery(
        &self,
        sender: AccountId,
        inbox: String,
        activity: &Value,
        condition: Condition,
    ) -> Result<(), Failure> {
        let id = activity["id"].as_str().unwrap_or_default();
        // 索引に入れられる長さに収まるように、ハッシュ値にする
        let unique_key = Some(format!(
            "activitypub_deliver:{}",
            sha256_base64(format!("{id} {inbox}").as_bytes())
        ));
        let job = Deliver {
            sender: sender.as_i64(),
            inbox,
            activity: activity.to_string(),
            condition,
        };
        let job = NewJob {
            unique_key,
            ..NewJob::new(Json(job)).map_err(Failure::new)?
        };
        self.jobs.enqueue(job).await.map_err(Failure::new)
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

    /// `object` を承認する、断る、または取り消すアクティビティ
    fn response_document(&self, kind: &str, actor: AccountId, object: &Value) -> Value {
        let actor = self.client.account_uri(actor);
        let object_id = object["id"].as_str().unwrap_or_default();
        let recipient = if kind == "Undo" {
            &object["object"]
        } else {
            &object["actor"]
        };
        json!({
            "@context": CONTEXT,
            "id": format!(
                "{actor}#{}/{}",
                kind.to_ascii_lowercase(),
                sha256_base64(object_id.as_bytes())
            ),
            "type": kind,
            "actor": actor,
            "object": object,
            "to": [recipient],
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
        struct Mentioned {
            id: AccountId,
            uri: String,
            page: String,
            username: String,
            host: String,
        }

        let post = &view.post;
        let author = self.client.account_uri(post.author);
        let in_body = post.body.spans().iter().filter_map(|span| match span.kind {
            SpanKind::Mention(id) => Some(id),
            SpanKind::Link(_) => None,
        });
        let ids: std::collections::BTreeSet<AccountId> =
            post.mentions.iter().copied().chain(in_body).collect();
        let mut mentioned = Vec::new();
        for id in ids {
            let Some(account) = self.client.store.find_account(id).await? else {
                continue;
            };
            let uri = match self.client.federation_store.find_actor(id).await? {
                Some(actor) => actor.uri,
                None => self.client.account_uri(id),
            };
            let host = account.handle.host.as_ref().unwrap_or(self.client.host());
            mentioned.push(Mentioned {
                id,
                page: match &account.origin_url {
                    Some(page) => page.as_str().to_owned(),
                    None => uri.clone(),
                },
                uri,
                host: host.as_str().to_owned(),
                username: account.handle.username,
            });
        }
        let content = crate::html::render(&post.body, |id| {
            let mentioned = mentioned.iter().find(|mentioned| mentioned.id == id)?;
            Some(MentionLink {
                href: mentioned.page.clone(),
                username: mentioned.username.clone(),
            })
        });
        mentioned.retain(|mentioned| post.mentions.contains(&mentioned.id));

        let mut to: Vec<&str> = Vec::new();
        let mut cc: Vec<&str> = Vec::new();
        let followers = format!("{author}/followers");
        match post.visibility {
            carabiner_domain::Visibility::Public => {
                to.push(PUBLIC);
                cc.push(&followers);
            }
            carabiner_domain::Visibility::Unlisted => {
                to.push(&followers);
                cc.push(PUBLIC);
            }
            carabiner_domain::Visibility::Followers => to.push(&followers),
        }
        cc.extend(mentioned.iter().map(|mentioned| &*mentioned.uri));

        let in_reply_to = match post.in_reply_to {
            Some(parent) => {
                let remote = self.client.federation_store.find_post_uri(parent).await?;
                Some(remote.unwrap_or_else(|| self.post_uri(parent)))
            }
            None => None,
        };
        let published = jiff::Timestamp::try_from(post.published_at).map_err(Failure::new)?;
        let tags: Vec<Value> = mentioned
            .iter()
            .map(|mentioned| {
                json!({
                    "type": "Mention",
                    "href": mentioned.uri,
                    "name": format!("@{}@{}", mentioned.username, mentioned.host),
                })
            })
            .collect();
        Ok(json!({
            "id": self.post_uri(post.id),
            "type": "Note",
            "attributedTo": author,
            "content": content,
            "published": published.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
            "inReplyTo": in_reply_to,
            "to": to,
            "cc": cc,
            "tag": tags,
        }))
    }

    fn post_uri(&self, id: carabiner_domain::PostId) -> String {
        format!("{}/posts/{}", self.client.origin, id.as_i64())
    }
}
