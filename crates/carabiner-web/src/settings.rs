//! 利用者自身の設定

use axum::Form;
use axum::extract::{Multipart, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use carabiner_domain::{
    Avatar, AvatarChange, CurrentUser, Error, Host, MediaKey, ProfileChange, Rejection,
    Restriction, RestrictionKind, RestrictionTarget, Role,
};
use maud::{Html, html};
use serde::Deserialize;

use crate::upload::{self, Upload};
use crate::{App, PageError, Viewer, view};

pub async fn index(Viewer(user): Viewer) -> Html {
    view::page(
        &user,
        "設定",
        "/settings",
        html! {
            h1 .heading { "設定" }
            nav .panel .menu aria-label="設定" {
                a href="/settings/profile" { "プロフィール" small { "表示名、アイコン、自己紹介" } }
                a href="/settings/password" { "パスワードの変更" }
                a href="/settings/blocks" { "ブロックとミュート" small { "アカウントとサーバー" } }
                a href="/invites" { "招待" small { "招待リンクを作って、人を招く" } }
                @if user.role == Role::Admin {
                    a href="/admin" { "サーバーの管理" small { "利用者、連合の遮断、アップロードの上限" } }
                }
                a href="/settings/delete" { "アカウントの削除" }
            }
            form method="post" action="/logout" { button .button .quiet { "ログアウトする" } }
        },
    )
}

/// 保存を終えて戻ってきたか
#[derive(Deserialize)]
pub struct Saved {
    saved: Option<String>,
}

struct ProfileForm {
    display_name: String,
    bio: String,
    removes_avatar: bool,
    /// 保存した新しいアイコン。変更を断られても、選び直さずに済む。
    avatar: Option<MediaKey>,
}

pub async fn profile_page(
    State(app): State<App>,
    Viewer(user): Viewer,
    Query(Saved { saved }): Query<Saved>,
) -> Result<Html, PageError> {
    let form = ProfileForm {
        display_name: user.account.display_name.clone(),
        bio: user.account.bio.text().to_owned(),
        removes_avatar: false,
        avatar: None,
    };
    let max_upload_bytes = app.instance.settings().await?.max_upload_bytes;
    Ok(profile_form(
        &user,
        &form,
        max_upload_bytes,
        saved.is_some(),
        None,
    ))
}

fn profile_form(
    user: &CurrentUser,
    form: &ProfileForm,
    max_upload_bytes: u64,
    is_saved: bool,
    error: Option<&str>,
) -> Html {
    view::page(
        user,
        "プロフィール",
        "/settings",
        html! {
            (view::settings_heading("プロフィール"))
            section .panel .pad {
                @if is_saved {
                    p .done role="status" { "保存しました。" a href=(view::account_path(&user.account)) { "プロフィールを見る" } }
                }
                (view::alert(error))
                form .fields method="post" action="/settings/profile" enctype="multipart/form-data" {
                    label for="display_name" { "表示名" }
                    input #display_name name="display_name" value=(form.display_name) dir="auto" autocomplete="nickname" aria-describedby="name-hint";
                    small #name-hint { "50 文字まで。空にすると、ユーザー名を表示します。" }
                    label for="bio" { "自己紹介" }
                    textarea #bio name="bio" rows="5" dir="auto" aria-describedby="bio-hint" { "\n" (form.bio) }
                    small #bio-hint { "1000 文字まで。URL とメンションはリンクになります。" }
                    label for="avatar" { "アイコン" }
                    div .kept {
                        @if let Some(media) = &form.avatar {
                            input type="hidden" name="avatar_media" value=(media.as_str());
                            span .avatar { img src={ "/media/" (media.as_str()) } alt="新しいアイコン"; }
                        } @else {
                            (view::avatar(&user.account))
                        }
                        @if matches!(user.account.avatar, Some(Avatar::Stored(_))) || form.avatar.is_some() {
                            label .check { input type="checkbox" name="remove_avatar" value="1" checked[form.removes_avatar]; "アイコンを使わない" }
                        }
                    }
                    input #avatar name="avatar" type="file" accept="image/jpeg,image/png,image/gif,image/webp" aria-describedby="avatar-hint";
                    small #avatar-hint { (view::megabytes(max_upload_bytes)) " MB までの画像。正方形に切り抜いて表示します。" }
                    button .button { "保存する" }
                }
            }
        },
    )
}

pub async fn change_profile(
    State(app): State<App>,
    Viewer(user): Viewer,
    mut fields: Multipart,
) -> Result<Response, PageError> {
    let max_upload_bytes = app.instance.settings().await?.max_upload_bytes;
    let mut form = ProfileForm {
        display_name: String::new(),
        bio: String::new(),
        removes_avatar: false,
        avatar: None,
    };
    let mut refused = None;
    let mut has_new_file = false;
    while let Some(field) = fields.next_field().await.map_err(|_| upload::BROKEN)? {
        match field.name().unwrap_or_default() {
            "display_name" => form.display_name = upload::read_text(field).await?,
            "bio" => form.bio = upload::read_text(field).await?,
            "remove_avatar" => form.removes_avatar = true,
            "avatar_media" => form.avatar = MediaKey::parse(&upload::read_text(field).await?),
            // ファイルの欄は 1 つなので、続きは保存しない
            "avatar" if !has_new_file => {
                has_new_file = true;
                match upload::store_file(&app, user.account.id, field, max_upload_bytes).await? {
                    Upload::Empty => {}
                    Upload::Stored(media) => {
                        form.avatar = Some(media);
                        form.removes_avatar = false;
                    }
                    Upload::Refused(rejection) => refused = Some(rejection),
                }
            }
            _ => {}
        }
    }
    let result = match refused {
        Some(rejection) => Err(rejection.into()),
        None => {
            let change = ProfileChange {
                display_name: form.display_name.clone(),
                bio: form.bio.clone(),
                avatar: match &form.avatar {
                    _ if form.removes_avatar => AvatarChange::Remove,
                    Some(media) => AvatarChange::Set(media.clone()),
                    None => AvatarChange::Keep,
                },
                approves_followers: user.account.approves_followers,
                shown_to_visitors: user.account.shown_to_visitors,
            };
            app.instance.change_profile(user.account.id, change).await
        }
    };
    match result {
        Ok(()) => Ok(Redirect::to("/settings/profile?saved=1").into_response()),
        Err(Error::Rejected(rejection)) => {
            let message = Some(view::message(rejection));
            let page = profile_form(&user, &form, max_upload_bytes, false, message);
            Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response())
        }
        Err(error) => Err(error.into()),
    }
}

#[derive(Deserialize)]
pub struct PasswordForm {
    current: String,
    new: String,
}

pub async fn password_page(Viewer(user): Viewer, Query(Saved { saved }): Query<Saved>) -> Html {
    password_form(&user, saved.is_some(), None)
}

fn password_form(user: &CurrentUser, is_saved: bool, error: Option<&str>) -> Html {
    view::page(
        user,
        "パスワードの変更",
        "/settings",
        html! {
            (view::settings_heading("パスワードの変更"))
            section .panel .pad {
                @if is_saved { p .done role="status" { "パスワードを変えました。" } }
                (view::alert(error))
                form .fields method="post" action="/settings/password" {
                    input type="hidden" name="username" value=(user.account.handle.username) autocomplete="username";
                    label for="current" { "今のパスワード" }
                    input #current name="current" type="password" required autocomplete="current-password";
                    label for="new" { "新しいパスワード" }
                    input #new name="new" type="password" required minlength="8" autocomplete="new-password" aria-describedby="new-hint";
                    small #new-hint { "8 文字以上にしてください。変えると、ほかの端末でのログインはすべて切れます。" }
                    button .button { "パスワードを変える" }
                }
            }
        },
    )
}

pub async fn change_password(
    State(app): State<App>,
    Viewer(user): Viewer,
    Form(form): Form<PasswordForm>,
) -> Result<Response, PageError> {
    let changed = app
        .instance
        .change_password(user.account.id, &form.current, &form.new)
        .await;
    match changed {
        Ok(token) => {
            let cookie = app.session_cookie(Some(&token));
            let next = Redirect::to("/settings/password?saved=1");
            Ok(([(header::SET_COOKIE, cookie)], next).into_response())
        }
        Err(Error::Rejected(rejection)) => {
            let message = match rejection {
                Rejection::WrongCredentials => "今のパスワードが違います。",
                rejection => view::message(rejection),
            };
            let page = password_form(&user, false, Some(message));
            Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response())
        }
        Err(error) => Err(error.into()),
    }
}

#[derive(Deserialize)]
pub struct HostQuery {
    #[serde(default)]
    pub host: String,
}

pub async fn restrictions(
    State(app): State<App>,
    Viewer(user): Viewer,
    Query(form): Query<HostQuery>,
) -> Result<Html, PageError> {
    restriction_page(&app, &user, &form.host, None).await
}

async fn restriction_page(
    app: &App,
    user: &CurrentUser,
    host: &str,
    error: Option<&str>,
) -> Result<Html, PageError> {
    let mut accounts = Vec::new();
    let mut hosts = Vec::new();
    for restriction in app.instance.restrictions(user.account.id).await? {
        match restriction.target {
            RestrictionTarget::Account(id) => {
                let account = match app.instance.account(id).await {
                    Ok(account) => Some(account),
                    Err(Error::Rejected(_)) => None,
                    Err(error) => return Err(error.into()),
                };
                accounts.push((id, account, restriction.kind));
            }
            RestrictionTarget::Host(host) => hosts.push((host, restriction.kind)),
        }
    }
    let label = |kind| match kind {
        RestrictionKind::Mute => "ミュート",
        RestrictionKind::Block => "ブロック",
    };
    Ok(view::page(
        user,
        "ブロックとミュート",
        "/settings",
        html! {
            (view::settings_heading("ブロックとミュート"))
            section .panel .pad {
                h2 { "サーバー全体を制限する" }
                (view::alert(error))
                form .fields method="get" action="/settings/blocks/host" {
                    label for="host" { "サーバーのドメイン" }
                    input #host name="host" value=(host) required autocapitalize="none" spellcheck="false" autocomplete="off" inputmode="url" placeholder="example.com" aria-describedby="host-hint";
                    small #host-hint { "サブドメインのアカウントにも及びます。" }
                    div .choice {
                        label .check { input type="radio" name="kind" value="mute" checked; "ミュート：投稿と通知を見ない" }
                        label .check { input type="radio" name="kind" value="block"; "ブロック：フォローも外し、自分の投稿を見せない" }
                    }
                    button .button .quiet { "内容を確かめる" }
                }
            }
            h2 .heading { "制限しているサーバー" }
            section .panel .list {
                @for (host, kind) in &hosts {
                    div .item {
                        span .grow { (host.as_str()) }
                        span .state { (label(*kind)) "中" }
                        form method="post" action="/settings/blocks/host/lift" {
                            input type="hidden" name="host" value=(host.as_str());
                            button .button .quiet name="kind" value=(if *kind == RestrictionKind::Block { "block" } else { "mute" }) { "解除する" }
                        }
                    }
                }
                @if hosts.is_empty() { p .empty { "ありません。" } }
            }
            h2 .heading { "制限しているアカウント" }
            section .panel .list {
                @for (id, account, kind) in &accounts {
                    div .item {
                        div .grow {
                            @match account {
                                Some(account) => (view::account_link(account)),
                                None => "今は表示できないアカウント",
                            }
                        }
                        span .state { (label(*kind)) "中" }
                        form method="post" action={ "/actions/accounts/" (id.as_i64()) (if *kind == RestrictionKind::Block { "/unblock" } else { "/unmute" }) } {
                            button .button .quiet { "解除する" }
                        }
                    }
                }
                @if accounts.is_empty() { p .empty { "ありません。アカウントは、そのプロフィールのページから制限できます。" } }
            }
        },
    ))
}

#[derive(Deserialize)]
pub struct HostRestriction {
    host: String,
    kind: HostRestrictionKind,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum HostRestrictionKind {
    Mute,
    Block,
}

impl HostRestriction {
    fn parse(&self) -> Result<Restriction, Rejection> {
        Ok(Restriction {
            target: RestrictionTarget::Host(
                Host::parse(self.host.trim()).ok_or(Rejection::InvalidHost)?,
            ),
            kind: match self.kind {
                HostRestrictionKind::Mute => RestrictionKind::Mute,
                HostRestrictionKind::Block => RestrictionKind::Block,
            },
        })
    }
}

/// サーバー全体を制限してよいか確かめる
pub async fn confirm_host(
    State(app): State<App>,
    Viewer(user): Viewer,
    Query(form): Query<HostRestriction>,
) -> Result<Response, PageError> {
    if let Err(rejection) = form.parse() {
        let message = Some(view::message(rejection));
        let page = restriction_page(&app, &user, &form.host, message).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }
    let is_block = form.kind == HostRestrictionKind::Block;
    let page = view::confirm_page(
        &user,
        &view::Confirmation {
            title: if is_block {
                "このサーバーをブロックしますか"
            } else {
                "このサーバーをミュートしますか"
            },
            detail: html! {
                p .subject { (form.host.trim()) }
                p {
                    @if is_block {
                        "このサーバーのアカウントとのフォローがすべて外れ、相手はあなたの投稿を見られなくなります。解除しても、フォローは戻りません。"
                    } @else {
                        "このサーバーのアカウントの投稿と通知が、あなたに表示されなくなります。フォローは外れません。"
                    }
                }
            },
            action: "/settings/blocks/host",
            fields: &[
                ("host", form.host.trim()),
                ("kind", if is_block { "block" } else { "mute" }),
            ],
            button: if is_block {
                "ブロックする"
            } else {
                "ミュートする"
            },
            cancel: "/settings/blocks",
        },
    );
    Ok(page.into_response())
}

pub async fn restrict_host(
    State(app): State<App>,
    Viewer(user): Viewer,
    Form(form): Form<HostRestriction>,
) -> Result<Redirect, PageError> {
    app.instance
        .restrict(user.account.id, &form.parse()?)
        .await?;
    Ok(Redirect::to("/settings/blocks"))
}

pub async fn lift_host(
    State(app): State<App>,
    Viewer(user): Viewer,
    Form(form): Form<HostRestriction>,
) -> Result<Redirect, PageError> {
    app.instance
        .lift_restriction(user.account.id, &form.parse()?)
        .await?;
    Ok(Redirect::to("/settings/blocks"))
}

#[derive(Deserialize)]
pub struct DeletionForm {
    password: String,
}

pub async fn delete_page(Viewer(user): Viewer) -> Html {
    deletion_form(&user, None)
}

fn deletion_form(user: &CurrentUser, error: Option<&str>) -> Html {
    view::page(
        user,
        "アカウントの削除",
        "/settings",
        html! {
            (view::settings_heading("アカウントの削除"))
            section .panel .pad {
                p .subject { (user.account.handle) " を削除しますか" }
                ul {
                    li { "投稿、フォロー、プロフィールがすべて消え、元に戻せません。" }
                    li { "ほかのサーバーにも削除を伝えますが、すぐに消えるとは限りません。" }
                    li { "同じユーザー名では、二度と登録できません。" }
                }
                (view::alert(error))
                form .fields method="post" action="/settings/delete" {
                    label for="password" { "確認のため、今のパスワードを入力してください" }
                    input #password name="password" type="password" required autocomplete="current-password";
                    div .actions {
                        button .button .danger { "アカウントを削除する" }
                        a .button .quiet href="/settings" { "やめる" }
                    }
                }
            }
        },
    )
}

pub async fn delete_account(
    State(app): State<App>,
    Viewer(user): Viewer,
    Form(form): Form<DeletionForm>,
) -> Result<Response, PageError> {
    let deleted = app
        .instance
        .delete_account(user.account.id, &form.password)
        .await;
    match deleted {
        Ok(()) => {
            let page = view::plain_page(
                "アカウントを削除しました",
                html! {
                    section .panel .pad {
                        h1 { "アカウントを削除しました" }
                        p { "ご利用ありがとうございました。" }
                    }
                },
            );
            let cookie = app.session_cookie(None);
            Ok(([(header::SET_COOKIE, cookie)], page).into_response())
        }
        Err(Error::Rejected(rejection)) => {
            let message = match rejection {
                Rejection::WrongCredentials => "今のパスワードが違います。",
                rejection => view::message(rejection),
            };
            let page = deletion_form(&user, Some(message));
            Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response())
        }
        Err(error) => Err(error.into()),
    }
}
