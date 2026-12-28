//! 投稿の作成

use axum::extract::{Multipart, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use carabiner_domain::{
    CurrentUser, Draft, DraftAttachment, Error, MediaKey, PostId, PostView, Rejection, Visibility,
};
use maud::{Html, html};

use crate::upload::{self, Upload};
use crate::{App, PageError, Viewer, view};

const MAX_IMAGES: usize = 4;

/// 書きかけの投稿
pub struct Composer {
    text: String,
    visibility: Visibility,
    reply_to: Option<PostId>,
    images: [ImageSlot; MAX_IMAGES],
}

impl Default for Composer {
    fn default() -> Self {
        Self {
            text: String::new(),
            visibility: Visibility::Public,
            reply_to: None,
            images: Default::default(),
        }
    }
}

#[derive(Default)]
struct ImageSlot {
    /// すでに保存した画像。投稿を断られても、選び直さずに済む。
    media: Option<MediaKey>,
    description: String,
    error: Option<Rejection>,
}

#[derive(serde::Deserialize)]
pub struct Target {
    reply_to: Option<i64>,
}

pub async fn page(
    State(app): State<App>,
    Viewer(user): Viewer,
    Query(target): Query<Target>,
) -> Result<Html, PageError> {
    let mut composer = Composer::default();
    let mut parent = None;
    if let Some(id) = target.reply_to.map(PostId::from_i64) {
        let view = app.instance.view_post(id, Some(user.account.id)).await?;
        composer.reply_to = Some(id);
        composer.visibility = view.post.visibility;
        // 返信先の投稿者にはドメインが届けるので、会話のほかの参加者だけを書いておく
        for mentioned in &view.post.mentions {
            if *mentioned == user.account.id || *mentioned == view.post.author {
                continue;
            }
            match app.instance.account(*mentioned).await {
                Ok(account) => composer.text.push_str(&format!("{} ", account.handle)),
                Err(Error::Rejected(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        parent = Some(view);
    }
    let max_upload_bytes = app.instance.settings().await?.max_upload_bytes;
    Ok(composer_page(
        &user,
        &composer,
        parent.as_ref(),
        max_upload_bytes,
        None,
    ))
}

fn composer_page(
    user: &CurrentUser,
    composer: &Composer,
    parent: Option<&PostView>,
    max_upload_bytes: u64,
    error: Option<&str>,
) -> Html {
    let title = if parent.is_some() { "返信" } else { "投稿" };
    view::page(
        user,
        title,
        "/compose",
        html! {
            h1 .heading { (title) }
            section .panel {
                @if let Some(parent) = parent {
                    div .quoted {
                        (view::account_link(&parent.author))
                        (view::body(parent, true))
                    }
                }
                (composer_form(composer, max_upload_bytes, true, error))
            }
        },
    )
}

pub fn composer_form(
    composer: &Composer,
    max_upload_bytes: u64,
    has_focus: bool,
    error: Option<&str>,
) -> Html {
    let has_images = composer
        .images
        .iter()
        .any(|image| image.media.is_some() || image.error.is_some());
    html! {
        form .composer method="post" action="/compose" enctype="multipart/form-data" {
            (view::alert(error))
            @if let Some(id) = composer.reply_to {
                input type="hidden" name="reply_to" value=(id.as_i64());
            }
            label .hidden for="text" { "本文" }
            // HTML では、`textarea` の先頭の改行 1 つが無視される
            textarea #text name="text" rows="4" dir="auto" autofocus[has_focus]
                placeholder=(if composer.reply_to.is_some() { "返信を書く" } else { "いま何をしていますか" }) { "\n" (composer.text) }
            details .attach open[has_images] {
                summary { (view::icon("image")) "画像を付ける" }
                p .note { "4 枚まで。1 枚の大きさは " (view::megabytes(max_upload_bytes)) " MB までです。" }
                @for (index, image) in composer.images.iter().enumerate() {
                    fieldset {
                        legend { "画像 " (index + 1) }
                        (view::alert(image.error.map(view::message)))
                        @if let Some(media) = &image.media {
                            input type="hidden" name={ "media-" (index) } value=(media.as_str());
                            div .kept {
                                img src={ "/media/" (media.as_str()) } alt="付ける画像";
                                label .check { input type="checkbox" name={ "remove-" (index) } value="1"; "この画像を付けない" }
                            }
                        } @else {
                            input type="file" name={ "image-" (index) } accept="image/jpeg,image/png,image/gif,image/webp" aria-label={ "画像 " (index + 1) " のファイル" };
                        }
                        label for={ "description-" (index) } { "代替テキスト" }
                        textarea id={ "description-" (index) } name={ "description-" (index) } rows="2" dir="auto" placeholder="画像の内容を、見えない人にも伝わるように書く" { "\n" (image.description) }
                    }
                }
            }
            div .submit {
                label .hidden for="visibility" { "公開範囲" }
                select #visibility name="visibility" {
                    @for (value, visibility, note) in [
                        ("public", Visibility::Public, "誰でも見られる"),
                        ("unlisted", Visibility::Unlisted, "公開の一覧に載せない"),
                        ("followers", Visibility::Followers, "フォロワーと宛先だけ"),
                        ("direct", Visibility::Direct, "本文に書いた相手だけ"),
                    ] {
                        option value=(value) selected[visibility == composer.visibility] {
                            (view::visibility_label(visibility)) "：" (note)
                        }
                    }
                }
                button .button { (if composer.reply_to.is_some() { "返信する" } else { "投稿する" }) }
            }
        }
    }
}

pub async fn publish(
    State(app): State<App>,
    Viewer(user): Viewer,
    mut form: Multipart,
) -> Result<Response, PageError> {
    let author = user.account.id;
    let max_upload_bytes = app.instance.settings().await?.max_upload_bytes;
    let mut composer = Composer::default();
    while let Some(field) = form.next_field().await.map_err(|_| upload::BROKEN)? {
        let name = field.name().unwrap_or_default().to_owned();
        let (name, index) = name.split_once('-').unwrap_or((&name, "0"));
        let Some(image) = index
            .parse()
            .ok()
            .and_then(|index: usize| composer.images.get_mut(index))
        else {
            continue;
        };
        match name {
            "text" => composer.text = upload::read_text(field).await?,
            "visibility" => {
                composer.visibility = match &*upload::read_text(field).await? {
                    "public" => Visibility::Public,
                    "unlisted" => Visibility::Unlisted,
                    "followers" => Visibility::Followers,
                    // 知らない値のときに、思ったより広く公開しない
                    _ => Visibility::Direct,
                }
            }
            "reply_to" => {
                let id = upload::read_text(field).await?;
                let id = id.parse().map_err(|_| Rejection::PostNotFound)?;
                composer.reply_to = Some(PostId::from_i64(id));
            }
            "media" => image.media = MediaKey::parse(&upload::read_text(field).await?),
            "remove" => image.media = None,
            "description" => image.description = upload::read_text(field).await?.trim().to_owned(),
            // 1 つの欄が受け取るファイルは 1 つなので、同じ欄の続きは保存しない
            "image" if image.media.is_none() => {
                match upload::store_file(&app, author, field, max_upload_bytes).await? {
                    Upload::Empty => {}
                    Upload::Stored(media) => image.media = Some(media),
                    Upload::Refused(rejection) => image.error = Some(rejection),
                }
            }
            _ => {}
        }
    }

    let message = if composer.images.iter().any(|image| image.error.is_some()) {
        "付けられない画像があります。"
    } else {
        let draft = Draft {
            warning: String::new(),
            text: composer.text.clone(),
            visibility: composer.visibility,
            in_reply_to: composer.reply_to,
            attachments: composer
                .images
                .iter()
                .filter_map(|image| {
                    Some(DraftAttachment {
                        media: image.media.clone()?,
                        description: image.description.clone(),
                    })
                })
                .collect(),
        };
        match app.instance.publish(author, draft).await {
            Ok(post) if post.in_reply_to.is_some() => {
                let id = post.id.as_i64();
                let path = format!("{}/{id}#p{id}", view::account_path(&user.account));
                return Ok(Redirect::to(&path).into_response());
            }
            Ok(_) => return Ok(Redirect::to("/").into_response()),
            Err(Error::Rejected(rejection)) => view::message(rejection),
            Err(error) => return Err(error.into()),
        }
    };
    let parent = match composer.reply_to {
        Some(id) => match app.instance.view_post(id, Some(author)).await {
            Ok(view) => Some(view),
            Err(Error::Rejected(_)) => None,
            Err(error) => return Err(error.into()),
        },
        None => None,
    };
    let page = composer_page(
        &user,
        &composer,
        parent.as_ref(),
        max_upload_bytes,
        Some(message),
    );
    Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response())
}
