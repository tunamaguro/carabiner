//! 管理者のページ

use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use carabiner_domain::{AccountId, CurrentUser, Error, Host, Rejection, Settings};
use maud::{Html, html};

use crate::settings::HostQuery;
use crate::{Admin, App, PageError, view};

fn heading(title: &str) -> Html {
    html! {
        div .heading { a href="/settings" { "設定" } a href="/admin" { "サーバーの管理" } h1 { (title) } }
    }
}

pub async fn index(Admin(user): Admin) -> Html {
    view::page(
        &user,
        "サーバーの管理",
        "/settings",
        html! {
            (view::settings_heading("サーバーの管理"))
            nav .panel .menu aria-label="サーバーの管理" {
                a href="/admin/accounts" { "利用者" small { "凍結とパスワードの再設定" } }
                a href="/admin/hosts" { "連合の遮断" small { "通信しないサーバー" } }
                a href="/admin/uploads" { "アップロードの上限" }
            }
        },
    )
}

pub async fn accounts(State(app): State<App>, Admin(user): Admin) -> Result<Html, PageError> {
    let accounts = app.instance.local_accounts(user.account.id).await?;
    Ok(view::page(
        &user,
        "利用者",
        "/settings",
        html! {
            (heading("利用者"))
            section .panel .list {
                @for account in &accounts {
                    @let action = |name: &str| format!("/admin/accounts/{}/{name}", account.id.as_i64());
                    div .item {
                        div .grow { (view::account_link(account)) }
                        @if account.suspended { span .state .warn { "凍結中" } }
                        a .button .quiet href=(action("password")) { "パスワードを再設定" }
                        @if account.suspended {
                            form method="post" action=(action("unsuspend")) { button .button .quiet { "凍結を解除する" } }
                        } @else if account.id != user.account.id {
                            a .button .quiet href=(action("suspend")) { "凍結する" }
                        }
                    }
                }
            }
        },
    ))
}

/// 利用者の凍結か、パスワードの再設定をしてよいか確かめる
pub async fn confirm_account(
    State(app): State<App>,
    Admin(user): Admin,
    Path((id, action)): Path<(i64, String)>,
) -> Result<Html, PageError> {
    let accounts = app.instance.local_accounts(user.account.id).await?;
    let account = accounts
        .iter()
        .find(|account| account.id.as_i64() == id)
        .ok_or(Rejection::AccountNotFound)?;
    let (title, detail, button) = match &*action {
        "suspend" => (
            "この利用者を凍結しますか",
            "ログインできなくなり、プロフィールと投稿が誰にも見えなくなります。あとで解除できます。",
            "凍結する",
        ),
        "password" => (
            "この利用者のパスワードを再設定しますか",
            "新しいパスワードを作って、次のページに表示します。今のパスワードは使えなくなり、この利用者のログインはすべて切れます。",
            "再設定する",
        ),
        _ => return Err(Rejection::AccountNotFound.into()),
    };
    Ok(view::confirm_page(
        &user,
        &view::Confirmation {
            title,
            detail: html! {
                (view::account_link(account))
                p { (detail) }
            },
            action: &format!("/admin/accounts/{id}/{action}"),
            fields: &[],
            button,
            cancel: "/admin/accounts",
        },
    ))
}

pub async fn act_on_account(
    State(app): State<App>,
    Admin(user): Admin,
    Path((id, action)): Path<(i64, String)>,
) -> Result<Response, PageError> {
    let admin = user.account.id;
    let target = AccountId::from_i64(id);
    match &*action {
        "suspend" => app.instance.suspend(admin, target).await?,
        "unsuspend" => app.instance.unsuspend(admin, target).await?,
        "password" => {
            let password = app.instance.reset_password_as_admin(admin, target).await?;
            let page = view::page(
                &user,
                "新しいパスワード",
                "/settings",
                html! {
                    (heading("新しいパスワード"))
                    section .panel .pad {
                        div .fields {
                            label for="password" { "新しいパスワード" }
                            input #password value=(password) readonly;
                            small { "このページを離れると、もう表示できません。本人に伝え、ログインしたあとに変えてもらってください。" }
                        }
                        p { a .button .quiet href="/admin/accounts" { "利用者の一覧へ戻る" } }
                    }
                },
            );
            return Ok(([(header::CACHE_CONTROL, "no-store")], page).into_response());
        }
        _ => return Err(Rejection::AccountNotFound.into()),
    }
    Ok(Redirect::to("/admin/accounts").into_response())
}

pub async fn hosts(State(app): State<App>, Admin(user): Admin) -> Result<Html, PageError> {
    host_page(&app, &user, "", None).await
}

async fn host_page(
    app: &App,
    user: &CurrentUser,
    host: &str,
    error: Option<&str>,
) -> Result<Html, PageError> {
    let hosts = app.instance.blocked_hosts(user.account.id).await?;
    Ok(view::page(
        user,
        "連合の遮断",
        "/settings",
        html! {
            (heading("連合の遮断"))
            section .panel .pad {
                p { "遮断したサーバーとは、投稿、フォロー、通知を一切やり取りしません。すべての利用者に及びます。" }
                (view::alert(error))
                form .fields method="get" action="/admin/hosts/block" {
                    label for="host" { "サーバーのドメイン" }
                    input #host name="host" value=(host) required autocapitalize="none" spellcheck="false" autocomplete="off" inputmode="url" placeholder="example.com" aria-describedby="host-hint";
                    small #host-hint { "サブドメインにも及びます。" }
                    button .button .quiet { "内容を確かめる" }
                }
            }
            h2 .heading { "遮断しているサーバー" }
            section .panel .list {
                @for host in &hosts {
                    div .item {
                        span .grow { (host.as_str()) }
                        form method="post" action="/admin/hosts/unblock" {
                            button .button .quiet name="host" value=(host.as_str()) { "遮断を解除する" }
                        }
                    }
                }
                @if hosts.is_empty() { p .empty { "ありません。" } }
            }
        },
    ))
}

/// 連合を遮断してよいか確かめる
pub async fn confirm_host(
    State(app): State<App>,
    Admin(user): Admin,
    Query(form): Query<HostQuery>,
) -> Result<Response, PageError> {
    let Some(host) = Host::parse(form.host.trim()) else {
        return refuse_host(&app, &user, &form.host).await;
    };
    let page = view::confirm_page(
        &user,
        &view::Confirmation {
            title: "このサーバーとの連合を遮断しますか",
            detail: html! {
                p .subject { (host.as_str()) }
                p { "このサーバーのアカウントとのフォローが、すべての利用者について外れます。遮断を解除しても、フォローは戻りません。" }
            },
            action: "/admin/hosts/block",
            fields: &[("host", host.as_str())],
            button: "遮断する",
            cancel: "/admin/hosts",
        },
    );
    Ok(page.into_response())
}

async fn refuse_host(app: &App, user: &CurrentUser, host: &str) -> Result<Response, PageError> {
    let message = Some(view::message(Rejection::InvalidHost));
    let page = host_page(app, user, host, message).await?;
    Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response())
}

pub async fn block_host(
    State(app): State<App>,
    Admin(user): Admin,
    Form(form): Form<HostQuery>,
) -> Result<Response, PageError> {
    let host = Host::parse(&form.host).ok_or(Rejection::InvalidHost)?;
    match app.instance.block_host(user.account.id, &host).await {
        Ok(()) => Ok(Redirect::to("/admin/hosts").into_response()),
        Err(Error::Rejected(Rejection::InvalidHost)) => refuse_host(&app, &user, &form.host).await,
        Err(error) => Err(error.into()),
    }
}

pub async fn unblock_host(
    State(app): State<App>,
    Admin(user): Admin,
    Form(form): Form<HostQuery>,
) -> Result<Redirect, PageError> {
    let host = Host::parse(&form.host).ok_or(Rejection::InvalidHost)?;
    app.instance.unblock_host(user.account.id, &host).await?;
    Ok(Redirect::to("/admin/hosts"))
}

pub async fn upload_limit(State(app): State<App>, Admin(user): Admin) -> Result<Html, PageError> {
    let limit = view::megabytes(app.instance.settings().await?.max_upload_bytes);
    Ok(upload_limit_form(&user, &limit.to_string(), None))
}

fn upload_limit_form(user: &CurrentUser, megabytes: &str, error: Option<&str>) -> Html {
    view::page(
        user,
        "アップロードの上限",
        "/settings",
        html! {
            (heading("アップロードの上限"))
            section .panel .pad {
                (view::alert(error))
                form .fields method="post" action="/admin/uploads" {
                    label for="megabytes" { "ファイル 1 つの大きさの上限（MB）" }
                    input #megabytes .short name="megabytes" type="number" inputmode="numeric" min="1" max=(MAX_MEGABYTES) value=(megabytes) required;
                    small { "すでにアップロードされたファイルには影響しません。" }
                    button .button { "保存する" }
                }
            }
        },
    )
}

/// アップロードしたファイルは、加工するときにメモリに載る。書き間違いでサーバーが止まらないように、上限を設ける。
const MAX_MEGABYTES: u64 = 1024;

#[derive(serde::Deserialize)]
pub struct UploadLimitForm {
    megabytes: String,
}

pub async fn change_upload_limit(
    State(app): State<App>,
    Admin(user): Admin,
    Form(form): Form<UploadLimitForm>,
) -> Result<Response, PageError> {
    let megabytes = form.megabytes.trim().parse();
    let Some(megabytes) = megabytes
        .ok()
        .filter(|megabytes| (1..=MAX_MEGABYTES).contains(megabytes))
    else {
        let error = "1 から 1024 までの整数で入力してください。";
        let page = upload_limit_form(&user, &form.megabytes, Some(error));
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    };
    let settings = Settings {
        max_upload_bytes: megabytes * view::BYTES_PER_MEGABYTE,
    };
    app.instance
        .change_settings(user.account.id, settings)
        .await?;
    Ok(Redirect::to("/admin").into_response())
}
