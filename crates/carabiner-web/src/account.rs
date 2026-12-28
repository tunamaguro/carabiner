//! プロフィール、検索、アカウントへの操作

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use carabiner_domain::{
    AccountId, AccountQuery, Error, FollowState, Position, Rejection, Restriction, RestrictionKind,
    RestrictionTarget,
};
use maud::{Html, html};

use crate::{App, PAGE_SIZE, Page, PageError, Viewer, view};

#[derive(serde::Deserialize)]
pub struct SearchForm {
    #[serde(default)]
    q: String,
}

pub async fn search(
    State(app): State<App>,
    Viewer(user): Viewer,
    Query(form): Query<SearchForm>,
) -> Result<Response, PageError> {
    let mut status = StatusCode::OK;
    let mut error = None;
    if !form.q.trim().is_empty() {
        let found = match form.q.parse::<AccountQuery>() {
            Ok(query) => app.instance.look_up_account(&query).await,
            Err(rejection) => Err(rejection.into()),
        };
        match found {
            Ok(account) => return Ok(Redirect::to(&view::account_path(&account)).into_response()),
            Err(Error::Rejected(rejection)) => {
                status = StatusCode::NOT_FOUND;
                error = Some(view::message(rejection));
            }
            // ドメインの書き間違いでも起こるので、入力を直せるようにフォームを出し直す
            Err(Error::Failed(failure)) => {
                tracing::error!(
                    error = &failure as &dyn std::error::Error,
                    "cannot look up an account"
                );
                status = StatusCode::INTERNAL_SERVER_ERROR;
                error = Some(
                    "相手のサーバーに問い合わせられませんでした。ドメインの綴りを確かめるか、時間をおいて、もう一度試してください。",
                );
            }
        }
    }
    let page = view::page(
        &user,
        "検索",
        "/search",
        html! {
            h1 .heading { "アカウントを探す" }
            section .panel .pad {
                (view::alert(error))
                form .fields method="get" action="/search" role="search" {
                    label for="q" { "ハンドルか URL" }
                    div .joined {
                        input #q name="q" type="search" value=(form.q) required autocapitalize="none" spellcheck="false" autocomplete="off" placeholder="@user@example.com" aria-describedby="q-hint";
                        button .button { "探す" }
                    }
                    small #q-hint { "ほかのサーバーの人は、@user@example.com の形のハンドルか、プロフィールのページの URL で探せます。" }
                }
            }
        },
    );
    Ok((status, page).into_response())
}

/// 本文の中のメンションから、アカウントの ID でプロフィールを開く
pub async fn by_id(
    State(app): State<App>,
    Viewer(_): Viewer,
    Path(id): Path<i64>,
) -> Result<Redirect, PageError> {
    let account = app.instance.account(AccountId::from_i64(id)).await?;
    Ok(Redirect::to(&view::account_path(&account)))
}

pub async fn profile(
    State(app): State<App>,
    Viewer(user): Viewer,
    Path(handle): Path<String>,
    Query(page): Query<Page>,
) -> Result<Response, PageError> {
    if !handle.starts_with('@') {
        return Err(crate::NO_PAGE);
    }
    let query = AccountQuery::Handle(handle.parse()?);
    let account = app.instance.look_up_account(&query).await?;
    let path = view::account_path(&account);
    if path[1..] != handle {
        return Ok(Redirect::to(&path).into_response());
    }

    let viewer = user.account.id;
    let before = page.before.map(Position::from_i64);
    let profile = app.instance.view_account(account.id, Some(viewer)).await?;
    let mut entries = app
        .instance
        .account_timeline(account.id, Some(viewer), before, PAGE_SIZE + 1)
        .await?;
    let has_older = entries.len() > PAGE_SIZE as usize;
    entries.truncate(PAGE_SIZE as usize);
    let last = entries.last().filter(|_| has_older);
    let reply_targets =
        crate::post::reply_targets(&app, &user, entries.iter().map(|entry| &entry.view)).await?;
    let relationship = profile.relationship;
    let account = &profile.account;
    let restrictions = if relationship.blocking || relationship.muting {
        app.instance.restrictions(viewer).await?
    } else {
        Vec::new()
    };
    let is_restricted = |kind| {
        let target = RestrictionTarget::Account(account.id);
        restrictions.contains(&Restriction { target, kind })
    };
    let restricted_host = restrictions.iter().find_map(|restriction| {
        let RestrictionTarget::Host(host) = &restriction.target else {
            return None;
        };
        let own = account.handle.host.as_ref()?;
        host.covers(own).then_some(host)
    });
    let action = |name: &str| format!("/actions/accounts/{}/{name}", account.id.as_i64());

    let page = view::page(
        &user,
        view::display_name(account),
        &path,
        html! {
            section .panel .profile {
                div .top {
                    (view::avatar(account))
                    div .actions {
                        @if account.id == viewer {
                            a .button .quiet href="/settings/profile" { "プロフィールを編集" }
                        } @else {
                            @match relationship.following {
                                None if relationship.blocking => {},
                                None => form method="post" action=(action("follow")) { button .button { "フォローする" } },
                                Some(FollowState::Pending) => {
                                    span .state { "承認待ち" }
                                    form method="post" action=(action("unfollow")) { button .button .quiet { "申請を取り消す" } }
                                },
                                Some(FollowState::Accepted) => {
                                    span .state { "フォロー中" }
                                    form method="post" action=(action("unfollow")) { button .button .quiet { "フォローを外す" } }
                                },
                            }
                        }
                    }
                }
                h1 { bdi { (view::display_name(account)) } }
                p .handle { (account.handle) }
                @if relationship.followed_by { p .state { "あなたをフォローしています" } }
                @if relationship.blocking { p .alert { "ブロックしています。互いのフォローは外れ、相手はあなたの投稿を見られません。" } }
                @else if relationship.muting { p .alert { "ミュートしています。このアカウントの投稿と通知は、ほかのページに出ません。" } }
                @if !account.bio.text().is_empty() { div .text dir="auto" { (view::rich_text(&account.bio)) } }
                dl .counts {
                    div { dt { "投稿" } dd { (profile.posts) } }
                    div { dt { "フォロー" } dd { (profile.following) } }
                    div { dt { "フォロワー" } dd { (profile.followers) } }
                }
                @if let Some(url) = &account.origin_url {
                    p .note { "数は、このサーバーが知っている分だけです。" a href=(url.as_str()) rel="nofollow noopener noreferrer" { "元のプロフィールを開く" } }
                }
                @if account.id != viewer {
                    details .restrict {
                        summary { "ミュートとブロック" }
                        div .actions {
                            @if is_restricted(RestrictionKind::Mute) {
                                form method="post" action=(action("unmute")) { button .button .quiet { "ミュートを解除する" } }
                            } @else if !relationship.muting {
                                form method="post" action=(action("mute")) { button .button .quiet { "ミュートする" } }
                            }
                            @if is_restricted(RestrictionKind::Block) {
                                form method="post" action=(action("unblock")) { button .button .quiet { "ブロックを解除する" } }
                            } @else if !relationship.blocking {
                                a .button .quiet href=(action("block")) { "ブロックする" }
                            }
                            @if let Some(host) = restricted_host {
                                a .button .quiet href="/settings/blocks" { (host.as_str()) " 全体の制限を見直す" }
                            } @else if let Some(host) = &account.handle.host {
                                a .button .quiet href={ "/settings/blocks?host=" (host.as_str()) } { (host.as_str()) " 全体を制限する" }
                            }
                        }
                    }
                }
            }
            section .panel {
                (view::timeline(&user, &entries, &reply_targets))
                @if entries.is_empty() {
                    div .empty { p { (if before.is_some() { "これより古い投稿はありません。" } else { "表示できる投稿はまだありません。" }) } }
                }
            }
            (view::older(&path, last.map(|entry| entry.position.as_i64()), "もっと古い投稿"))
        },
    );
    Ok(page.into_response())
}

/// アカウントをブロックしてよいか確かめる
pub async fn confirm(
    State(app): State<App>,
    Viewer(user): Viewer,
    Path((id, action)): Path<(i64, String)>,
) -> Result<Html, PageError> {
    let account = app.instance.account(AccountId::from_i64(id)).await?;
    if action != "block" {
        return Err(Rejection::AccountNotFound.into());
    }
    Ok(view::confirm_page(
        &user,
        &view::Confirmation {
            title: "このアカウントをブロックしますか",
            detail: html! {
                (view::account_link(&account))
                p { "互いのフォローが外れ、相手はあなたの投稿を見られなくなります。ブロックを解除しても、フォローは戻りません。" }
            },
            action: &format!("/actions/accounts/{id}/block"),
            fields: &[],
            button: "ブロックする",
            cancel: &view::account_path(&account),
        },
    ))
}

pub async fn act(
    State(app): State<App>,
    Viewer(user): Viewer,
    Path((id, action)): Path<(i64, String)>,
    headers: HeaderMap,
) -> Result<Redirect, PageError> {
    let viewer = user.account.id;
    let target = AccountId::from_i64(id);
    let restriction = |kind| Restriction {
        target: RestrictionTarget::Account(target),
        kind,
    };
    let instance = &app.instance;
    match &*action {
        "follow" => instance.follow(viewer, target).await?,
        "unfollow" => instance.unfollow(viewer, target).await?,
        "mute" => {
            instance
                .restrict(viewer, &restriction(RestrictionKind::Mute))
                .await?;
        }
        "unmute" => {
            instance
                .lift_restriction(viewer, &restriction(RestrictionKind::Mute))
                .await?;
        }
        "block" => {
            instance
                .restrict(viewer, &restriction(RestrictionKind::Block))
                .await?;
            return Ok(Redirect::to(&format!("/accounts/{id}")));
        }
        "unblock" => {
            instance
                .lift_restriction(viewer, &restriction(RestrictionKind::Block))
                .await?;
        }
        _ => return Err(Rejection::AccountNotFound.into()),
    }
    Ok(crate::back(&app, &headers, &format!("/accounts/{id}"), ""))
}
