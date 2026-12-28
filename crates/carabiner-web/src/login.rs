//! ログインと、招待による登録

use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use carabiner_domain::{CurrentUser, Error, Rejection, Token};
use maud::{Html, html};
use serde::Deserialize;

use crate::{App, PageError, Viewer, view};

/// Cookie の寿命。ログインの期限はサーバー側で管理するので、ブラウザが許す上限の 400 日にする。
const COOKIE_MAX_AGE: u32 = 400 * 24 * 60 * 60;

impl App {
    fn is_encrypted(&self) -> bool {
        self.origin.starts_with("https://")
    }

    /// 名前が `__Host-` で始まる Cookie は、このホスト自身が暗号化された通信で設定したものに限られる
    fn cookie_name(&self) -> &'static str {
        if self.is_encrypted() {
            "__Host-session"
        } else {
            "session"
        }
    }

    /// ログインを保存させる `Set-Cookie` の値。`None` なら、保存したログインを消させる。
    pub fn session_cookie(&self, token: Option<&Token>) -> String {
        format!(
            "{}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
            self.cookie_name(),
            token.map_or("", Token::as_str),
            token.map_or(0, |_| COOKIE_MAX_AGE),
            if self.is_encrypted() { "; Secure" } else { "" },
        )
    }

    fn session_token(&self, headers: &HeaderMap) -> Option<Token> {
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|cookies| cookies.to_str().ok())
            .flat_map(|cookies| cookies.split(';'))
            .filter_map(|cookie| cookie.trim().split_once('='))
            .find(|(name, _)| *name == self.cookie_name())
            .and_then(|(_, token)| Token::parse(token))
    }
}

pub async fn current_user(
    app: &App,
    headers: &HeaderMap,
) -> Result<Option<CurrentUser>, PageError> {
    match app.session_token(headers) {
        Some(token) => Ok(app.instance.current_user(&token).await?),
        None => Ok(None),
    }
}

#[derive(Deserialize, Default)]
pub struct LoginForm {
    /// ログインしたあとに開くパス
    #[serde(default)]
    next: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
}

pub async fn login_page(
    State(app): State<App>,
    headers: HeaderMap,
    Query(form): Query<LoginForm>,
) -> Result<Response, PageError> {
    if current_user(&app, &headers).await?.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    Ok(login_form(&form, None).into_response())
}

pub fn login_form(form: &LoginForm, error: Option<&str>) -> Html {
    view::plain_page(
        "ログイン",
        html! {
            section .panel .pad {
                h1 { "ログイン" }
                (view::alert(error))
                form .fields method="post" action="/login" {
                    input type="hidden" name="next" value=(form.next);
                    label for="username" { "ユーザー名" }
                    input #username name="username" value=(form.username) required autocomplete="username" autocapitalize="none" spellcheck="false";
                    label for="password" { "パスワード" }
                    input #password name="password" type="password" required autocomplete="current-password";
                    button .button { "ログインする" }
                }
            }
            p .note { "登録するには、利用者から招待リンクを受け取ってください。パスワードを忘れたときは、管理者に再設定を頼んでください。" }
        },
    )
}

pub async fn log_in(
    State(app): State<App>,
    Form(form): Form<LoginForm>,
) -> Result<Response, PageError> {
    match app
        .instance
        .log_in(form.username.trim(), &form.password)
        .await
    {
        Ok(token) => {
            // `//` や `/\` で始まるパスは、ブラウザが別のサイトの URL とみなす
            let is_own_path = form.next.starts_with('/')
                && !form.next.starts_with("//")
                && form
                    .next
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && b != b'\\');
            let next = if is_own_path { &form.next } else { "/" };
            let cookie = app.session_cookie(Some(&token));
            Ok(([(header::SET_COOKIE, cookie)], Redirect::to(next)).into_response())
        }
        Err(Error::Rejected(rejection)) => {
            let page = login_form(&form, Some(view::message(rejection)));
            Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response())
        }
        Err(error) => Err(error.into()),
    }
}

pub async fn log_out(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, PageError> {
    if let Some(token) = app.session_token(&headers) {
        app.instance.log_out(&token).await?;
    }
    let cookie = app.session_cookie(None);
    Ok(([(header::SET_COOKIE, cookie)], Redirect::to("/login")))
}

#[derive(Deserialize)]
pub struct RegisterForm {
    username: String,
    password: String,
}

pub async fn register_page(
    State(app): State<App>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Html, PageError> {
    let invite = Token::parse(&token).ok_or(Rejection::InviteUnusable)?;
    app.instance.check_invite(&invite).await?;
    if current_user(&app, &headers).await?.is_some() {
        return Ok(view::plain_page(
            "招待リンク",
            html! {
                section .panel .pad {
                    h1 { "招待リンク" }
                    p { "あなたはすでにログインしています。このページの URL を、招待する人に送ってください。" }
                    p { a .button .quiet href="/" { "ホームを開く" } }
                }
            },
        ));
    }
    Ok(register_form(&invite, "", None))
}

fn register_form(invite: &Token, username: &str, error: Option<&str>) -> Html {
    view::plain_page(
        "登録",
        html! {
            section .panel .pad {
                h1 { "登録" }
                (view::alert(error))
                form .fields method="post" action={ "/invite/" (invite.as_str()) } {
                    label for="username" { "ユーザー名" }
                    input #username name="username" value=(username) required maxlength="30" autocomplete="username" autocapitalize="none" spellcheck="false" aria-describedby="username-hint";
                    small #username-hint { "半角の英数字と「_」を使えます。あとから変えられません。" }
                    label for="password" { "パスワード" }
                    input #password name="password" type="password" required minlength="8" autocomplete="new-password" aria-describedby="password-hint";
                    small #password-hint { "8 文字以上にしてください。" }
                    button .button { "登録する" }
                }
            }
        },
    )
}

pub async fn register(
    State(app): State<App>,
    Path(token): Path<String>,
    Form(form): Form<RegisterForm>,
) -> Result<Response, PageError> {
    let invite = Token::parse(&token).ok_or(Rejection::InviteUnusable)?;
    let username = form.username.trim();
    match app
        .instance
        .register(&invite, username, &form.password)
        .await
    {
        Ok(token) => {
            let cookie = app.session_cookie(Some(&token));
            Ok(([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response())
        }
        Err(Error::Rejected(rejection)) if rejection != Rejection::InviteUnusable => {
            let page = register_form(&invite, username, Some(view::message(rejection)));
            Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response())
        }
        Err(error) => Err(error.into()),
    }
}

pub async fn invites(Viewer(user): Viewer) -> Html {
    invite_page(&user, None)
}

pub async fn invite(
    State(app): State<App>,
    Viewer(user): Viewer,
) -> Result<impl IntoResponse, PageError> {
    let invite = app.instance.invite(user.account.id).await?;
    let url = format!("{}/invite/{}", app.origin, invite.token.as_str());
    Ok(invite_page(&user, Some(&url)))
}

fn invite_page(user: &CurrentUser, url: Option<&str>) -> Html {
    view::page(
        user,
        "招待",
        "/settings",
        html! {
            (view::settings_heading("招待"))
            section .panel .pad {
                p { "招待リンクを送ると、受け取った人がこのサーバーに登録できます。リンクは 1 人だけが使え、7 日で期限が切れます。" }
                @if let Some(url) = url {
                    div .fields {
                        label for="invite" { "新しい招待リンク" }
                        input #invite value=(url) readonly;
                        small { "このページを離れると、もう表示できません。コピーして送ってください。" }
                    }
                }
                form .actions method="post" action="/invites" {
                    button .button .quiet[url.is_some()] { (if url.is_some() { "もう 1 つ作る" } else { "招待リンクを作る" }) }
                }
            }
        },
    )
}
