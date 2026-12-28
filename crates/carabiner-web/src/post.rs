//! ホームタイムライン、スレッド、投稿への操作

use std::collections::{HashMap, HashSet};

use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use carabiner_domain::{CurrentUser, Emoji, Error, Position, PostId, PostView, Rejection};
use maud::{Html, html};

use crate::{App, PAGE_SIZE, Page, PageError, Viewer, compose, login, view};

pub async fn home(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> Result<Html, PageError> {
    let Some(user) = login::current_user(&app, &headers).await? else {
        return Ok(login::login_form(&login::LoginForm::default(), None));
    };
    let viewer = user.account.id;
    let before = page.before.map(Position::from_i64);
    let entries = app
        .instance
        .home_timeline(viewer, before, PAGE_SIZE)
        .await?;
    let mut last = entries.last().map(|entry| entry.position);
    // 同じ投稿は 1 つにまとまるので、少なくても続きがないとは限らない
    if entries.len() < PAGE_SIZE as usize && last.is_some() {
        let rest = app.instance.home_timeline(viewer, last, 1).await?;
        last = last.filter(|_| !rest.is_empty());
    }
    let reply_targets = reply_targets(&app, &user, entries.iter().map(|entry| &entry.view)).await?;
    let max_upload_bytes = app.instance.settings().await?.max_upload_bytes;
    Ok(view::page(
        &user,
        "ホーム",
        "/",
        html! {
            h1 .heading { "ホーム" }
            @if before.is_none() {
                section .panel .desk-only {
                    (compose::composer_form(&compose::Composer::default(), max_upload_bytes, false, None))
                }
            }
            section .panel {
                (view::timeline(&user, &entries, &reply_targets))
                @if entries.is_empty() {
                    div .empty {
                        @if before.is_some() {
                            p { "これより古い投稿はありません。" }
                        } @else {
                            p { "まだ投稿がありません。" }
                            p { "ほかのサーバーの人は、" a href="/search" { "検索" } "で見つけてフォローできます。フォローした人の投稿は、ここに並びます。" }
                        }
                    }
                }
            }
            (view::older("/", last.map(Position::as_i64), "もっと古い投稿"))
        },
    ))
}

/// 返信の投稿それぞれについて、返信先の投稿者を調べる
pub async fn reply_targets(
    app: &App,
    user: &CurrentUser,
    views: impl Iterator<Item = &PostView>,
) -> Result<view::ReplyTargets, PageError> {
    let mut targets = view::ReplyTargets::new();
    for parent in views.filter_map(|view| view.post.in_reply_to) {
        if targets.contains_key(&parent) {
            continue;
        }
        match app.instance.view_post(parent, Some(user.account.id)).await {
            Ok(view) => {
                targets.insert(parent, view.author.handle);
            }
            Err(Error::Rejected(_)) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(targets)
}

/// 1 ページで見せる会話の長さの上限
const MAX_THREAD_POSTS: u32 = 300;

struct Reply<'a> {
    /// 開いている投稿への返信なら 0、その返信なら 1 と数える
    depth: usize,
    view: &'a PostView,
}

pub async fn thread(
    State(app): State<App>,
    Viewer(user): Viewer,
    Path((handle, id)): Path<(String, String)>,
) -> Result<Response, PageError> {
    if !handle.starts_with('@') {
        return Err(crate::NO_PAGE);
    }
    let id = PostId::from_i64(id.parse().map_err(|_| Rejection::PostNotFound)?);
    let thread = app
        .instance
        .thread(id, Some(user.account.id), MAX_THREAD_POSTS)
        .await?;
    let views = thread.posts;
    let focus = views
        .iter()
        .find(|view| view.post.id == id)
        .ok_or(Rejection::PostNotFound)?;
    if focus.author.handle.to_string() != handle {
        return Ok(Redirect::to(&view::post_path(focus)).into_response());
    }

    let by_id: HashMap<PostId, &PostView> = views.iter().map(|view| (view.post.id, view)).collect();
    // 他のサーバーの投稿は循環して返信し合っていることがあるので、並べた投稿を覚えておく
    let mut shown = HashSet::from([id]);
    let mut ancestors = Vec::new();
    let mut child = focus;
    while let Some(parent) = child.post.in_reply_to.and_then(|id| by_id.get(&id))
        && shown.insert(parent.post.id)
    {
        ancestors.push(*parent);
        child = parent;
    }
    ancestors.reverse();
    let mut replies = Vec::new();
    let mut waiting = vec![Reply {
        depth: 0,
        view: focus,
    }];
    while let Some(Reply { depth, view }) = waiting.pop() {
        let first_child = waiting.len();
        for child in &views {
            if child.post.in_reply_to == Some(view.post.id) && shown.insert(child.post.id) {
                waiting.push(Reply {
                    depth: depth + 1,
                    view: child,
                });
            }
        }
        waiting[first_child..].reverse();
        if view.post.id != id {
            replies.push(Reply {
                depth: depth - 1,
                view,
            });
        }
    }
    let others: Vec<_> = views
        .iter()
        .filter(|view| !shown.contains(&view.post.id))
        .collect();
    let reply_targets: view::ReplyTargets = views
        .iter()
        .map(|view| (view.post.id, view.author.handle.clone()))
        .collect();

    let page = view::page(
        &user,
        "スレッド",
        "",
        html! {
            h1 .heading { "スレッド" }
            section .panel {
                @if thread.omits_ancestors {
                    p .missing { "会話が長いため、これより前の投稿を省いています。いちばん上の投稿の日時を押すと、続きを見られます。" }
                } @else if child.post.in_reply_to.is_some_and(|parent| !by_id.contains_key(&parent)) {
                    p .missing { "この前の投稿は表示できません。削除されたか、このサーバーに届いていないか、見られる人が限られているか、あなたがミュートかブロックをしている人の投稿です。" }
                }
                @for view in ancestors {
                    div .linked { (view::post(&user, view, &reply_targets, html! {})) }
                }
                article .focus #{ "p" (id.as_i64()) } {
                    (view::account_link(&focus.author))
                    (view::body(focus, false))
                    p .meta {
                        (view::time(focus.post.published_at)) " · " (view::visibility_label(focus.post.visibility))
                    }
                    (view::post_actions(&user, focus))
                    p { a .button .quiet href={ "/compose?reply_to=" (id.as_i64()) } { "この投稿に返信する" } }
                }
                @for Reply { depth, view } in replies {
                    div .reply .(format!("depth{}", depth.min(3))) { (view::post(&user, view, &reply_targets, html! {})) }
                }
                @if thread.omits_replies {
                    p .missing { "返信が多いため、一部だけを表示しています。返信の日時を押すと、その続きを見られます。" }
                }
            }
            @if !others.is_empty() {
                h2 .heading { "この会話のほかの投稿" }
                section .panel {
                    @for view in others { (view::post(&user, view, &reply_targets, html! {})) }
                }
            }
        },
    );
    Ok(page.into_response())
}

/// 投稿を削除してよいか確かめる
pub async fn confirm(
    State(app): State<App>,
    Viewer(user): Viewer,
    Path((id, action)): Path<(i64, String)>,
) -> Result<Html, PageError> {
    let post = app
        .instance
        .view_post(PostId::from_i64(id), Some(user.account.id))
        .await?;
    if action != "delete" {
        return Err(Rejection::PostNotFound.into());
    }
    if post.post.author != user.account.id {
        return Err(Rejection::NotPermitted.into());
    }
    Ok(view::confirm_page(
        &user,
        &view::Confirmation {
            title: "この投稿を削除しますか",
            detail: html! {
                p { "削除した投稿は元に戻せません。ほかのサーバーにも削除を伝えますが、すぐに消えるとは限りません。" }
                (view::excerpt(&post))
            },
            action: &format!("/actions/posts/{id}/delete"),
            fields: &[],
            button: "削除する",
            cancel: &view::post_path(&post),
        },
    ))
}

#[derive(serde::Deserialize)]
pub struct ReactionForm {
    /// 空なら、いいねを表す
    #[serde(default)]
    emoji: String,
}

pub async fn act(
    State(app): State<App>,
    Viewer(user): Viewer,
    Path((id, action)): Path<(i64, String)>,
    headers: HeaderMap,
    Form(form): Form<ReactionForm>,
) -> Result<Redirect, PageError> {
    let viewer = user.account.id;
    let post = PostId::from_i64(id);
    let emoji = match form.emoji.trim() {
        "" => None,
        text => Some(Emoji::parse(text).ok_or(PageError::Refused(
            StatusCode::UNPROCESSABLE_ENTITY,
            "リアクションには、絵文字を 1 つだけ入力してください。",
        ))?),
    };
    match &*action {
        "react" => app.instance.react(viewer, post, emoji).await?,
        "unreact" => {
            app.instance
                .cancel_reaction(viewer, post, emoji.as_ref())
                .await?;
        }
        "boost" => app.instance.boost(viewer, post).await?,
        "unboost" => app.instance.cancel_boost(viewer, post).await?,
        "delete" => {
            app.instance.delete_post(viewer, post).await?;
            return Ok(Redirect::to(&view::account_path(&user.account)));
        }
        _ => return Err(Rejection::PostNotFound.into()),
    }
    Ok(crate::back(&app, &headers, "/", &format!("#p{id}")))
}
