//! どのページにも共通の見た目

use carabiner_domain::{
    Account, Attachment, AttachmentKind, Avatar, CurrentUser, Handle, Post, PostId, PostView,
    Rejection, RichText, SpanKind, TimelineEntry, Visibility,
};
use maud::{DOCTYPE, Html, html};

pub const STYLE: &str = include_str!("../assets/style.css");

pub const BYTES_PER_MEGABYTE: u64 = 1024 * 1024;

/// 内容が変わったときに URL も変わるので、ブラウザに期限なしで保存させられる
static STYLE_URL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(STYLE, &mut hasher);
    let version = std::hash::Hasher::finish(&hasher);
    format!("/assets/style.css?v={version:x}")
});

/// ログインしている利用者に見せるページ。`path` は、開いているページのパスである。
pub fn page(user: &CurrentUser, title: &str, path: &str, body: Html) -> Html {
    let profile = account_path(&user.account);
    document(
        title,
        html! {
            a .skip href="#main" { "本文へ移動" }
            div .shell {
                header .side {
                    a .brand href="/" { (icon("brand")) "carabiner" }
                    nav aria-label="メニュー" {
                        @for (href, name, label) in [
                            ("/", "home", "ホーム"),
                            ("/search", "search", "検索"),
                            ("/compose", "compose", "投稿"),
                            ("/notifications", "bell", "通知"),
                            (&profile, "user", "自分"),
                            ("/settings", "settings", "設定"),
                        ] {
                            a href=(href) aria-current=[(href == path).then_some("page")] {
                                (icon(name)) span { (label) }
                            }
                        }
                    }
                }
                main #main { (body) }
            }
        },
    )
}

/// ログインしていない人に見せるページ
pub fn plain_page(title: &str, body: Html) -> Html {
    document(
        title,
        html! {
            main .plain {
                a .brand href="/" { (icon("brand")) "carabiner" }
                (body)
            }
        },
    )
}

pub fn error_page(message: &str) -> Html {
    plain_page(
        "表示できません",
        html! {
            section .panel .pad {
                h1 { "表示できません" }
                p { (message) }
                p { a .button .quiet href="/" { "ホームを開く" } }
            }
        },
    )
}

fn document(title: &str, body: Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="ja" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover";
                meta name="color-scheme" content="light dark";
                title { (title) " - carabiner" }
                link rel="stylesheet" href=(*STYLE_URL);
                link rel="icon" type="image/svg+xml" href="/assets/icon.svg";
            }
            body {
                svg .sprite width="0" height="0" aria-hidden="true" {
                    @for (name, shape) in ICONS {
                        symbol id={ "i-" (name) } viewBox="0 0 24 24" { path d=(shape); }
                    }
                }
                (body)
            }
        }
    }
}

const ICONS: &[(&str, &str)] = &[
    (
        "brand",
        "M5 9.5V8a4.5 4.5 0 0 1 4.5-4.5h5.7a4.3 4.3 0 0 1 4.1 5.6l-2.7 8.4a4.3 4.3 0 0 1-4.1 3H9.5A4.5 4.5 0 0 1 5 16v-1.5l3.2-4.5",
    ),
    ("home", "M4 11l8-7 8 7v9h-5.5v-6h-5v6H4z"),
    (
        "search",
        "M4.5 11a6.5 6.5 0 1 0 13 0a6.5 6.5 0 1 0-13 0M16 16l4.5 4.5",
    ),
    (
        "compose",
        "M4 20l1-4.5L16 4.5l3.5 3.5L8.5 19zM13.5 7l3.5 3.5",
    ),
    ("bell", "M6.5 16v-5a5.5 5.5 0 0 1 11 0v5l1.5 2H5zM10 21h4"),
    (
        "user",
        "M8 8a4 4 0 1 0 8 0a4 4 0 1 0-8 0M4.5 20.5a7.5 7.5 0 0 1 15 0",
    ),
    (
        "settings",
        "M4 7.5h9M18 7.5h2M4 16.5h2M11 16.5h9M13 7.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0M6 16.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0",
    ),
    ("reply", "M9.5 6L4 11.5 9.5 17M4 11.5h10a6 6 0 0 1 6 6V19"),
    (
        "boost",
        "M7.5 3.5L4 7l3.5 3.5M4 7h12a4 4 0 0 1 4 4v1M16.5 20.5L20 17l-3.5-3.5M20 17H8a4 4 0 0 1-4-4v-1",
    ),
    (
        "heart",
        "M12 20S4 15.3 4 9.3A4.3 4.3 0 0 1 12 7a4.3 4.3 0 0 1 8 2.3C20 15.3 12 20 12 20z",
    ),
    (
        "smile",
        "M3.5 12a8.5 8.5 0 1 0 17 0a8.5 8.5 0 1 0-17 0M8.5 14.2a4.2 4.2 0 0 0 7 0M9 9.5v.5M15 9.5v.5",
    ),
    ("trash", "M5 7h14M10 4h4M7 7l1 13h8l1-13"),
    (
        "external",
        "M13.5 5H19v5.5M19 5l-8.5 8.5M10 6.5H5.5v12h12V14",
    ),
    ("lock", "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3"),
    ("unlisted", "M6 11h12v9H6zM8.5 11V7.5a3.5 3.5 0 0 1 6.8-1.2"),
    ("image", "M4 5h16v14H4zM4 16l5-5 4 4 2.5-2.5L20 17M15 9v.5"),
];

pub fn icon(name: &str) -> Html {
    html! { svg .icon aria-hidden="true" { use href={ "#i-" (name) } {} } }
}

/// 操作を断った理由を、操作した人に伝える文
pub fn message(rejection: Rejection) -> &'static str {
    match rejection {
        Rejection::InvalidUsername => {
            "ユーザー名には、半角の英数字と「_」を使って 1 文字から 30 文字で入力してください。"
        }
        Rejection::UsernameTaken => "このユーザー名は使えません。別のユーザー名にしてください。",
        Rejection::PasswordTooShort => "パスワードは 8 文字以上にしてください。",
        Rejection::WrongCredentials => "ユーザー名かパスワードが違います。",
        Rejection::AccountSuspended => {
            "このアカウントは凍結されています。サーバーの管理者に問い合わせてください。"
        }
        Rejection::TooManyAttempts => {
            "ログインの失敗が続いたため、しばらく受け付けません。時間を置いてから、もう一度試してください。"
        }
        Rejection::RegistrationClosed => "このサーバーは、今この方法での登録を受け付けていません。",
        Rejection::InvalidEmailAddress => {
            "メールアドレスを「name@example.com」の形で入力してください。"
        }
        Rejection::AlreadyApplied => "このメールアドレスでは、すでに申請しています。",
        Rejection::ApplicationNotFound => {
            "申請が見つかりません。期限が切れたか、すでに処理されています。"
        }
        Rejection::MailNotConfigured => {
            "このサーバーはメールを送れないため、申請を受け付けられません。"
        }
        Rejection::MessageTooLong => "文章が長すぎます。短くしてください。",
        Rejection::InviteUnusable => {
            "この招待リンクは使えません。期限が切れたか、すでに使われています。招待した人に、新しいリンクを頼んでください。"
        }
        Rejection::NotPermitted => "この操作をする権限がありません。",
        Rejection::AccountNotFound => "アカウントが見つかりません。",
        Rejection::PostNotFound => {
            "投稿が見つかりません。削除されたか、見られる人が限られています。"
        }
        Rejection::EmptyPost => "本文を書くか、画像を付けてください。",
        Rejection::PostTooLong => "本文が長すぎます。5000 文字までにしてください。",
        Rejection::TooManyAttachments => "付けられる画像は 4 枚までです。",
        Rejection::DescriptionTooLong => "代替テキストは 1500 文字までにしてください。",
        Rejection::DisplayNameTooLong => "表示名は 50 文字までにしてください。",
        Rejection::BioTooLong => "自己紹介は 1000 文字までにしてください。",
        Rejection::CannotFollowSelf => "自分をフォローすることはできません。",
        Rejection::CannotFollowBlocked => {
            "あなたか相手がブロックしているため、フォローできません。"
        }
        Rejection::CannotBoost => "公開範囲を限った投稿はブーストできません。",
        Rejection::CannotRestrictSelf => "自分をブロックやミュートすることはできません。",
        Rejection::CannotSuspendSelf => "自分のアカウントは凍結できません。",
        Rejection::MediaNotFound => "ファイルが見つかりません。もう一度選んでください。",
        Rejection::MediaTooLarge => "ファイルが大きすぎます。",
        Rejection::StorageFull => "アップロードできる総量の上限に達しました。",
        Rejection::UnsupportedMedia => {
            "このファイルは使えません。1 億画素までの JPEG、PNG、GIF、WebP の画像を選んでください。"
        }
        Rejection::InvalidWord => "ミュートするキーワードを入力してください。",
        Rejection::InvalidHost => {
            "サーバーのドメインを「example.com」の形で入力してください。このサーバー自身は指定できません。"
        }
    }
}

/// 上限を超えない大きさを案内できるように、端数を切り捨てる
pub fn megabytes(bytes: u64) -> u64 {
    bytes / BYTES_PER_MEGABYTE
}

/// 設定の下のページの見出し
pub fn settings_heading(title: &str) -> Html {
    html! {
        div .heading { a href="/settings" { "設定" } h1 { (title) } }
    }
}

/// 送信した内容に問題があったことを、フォームの上で伝える
pub fn alert(message: Option<&str>) -> Html {
    html! { @if let Some(message) = message { p .alert role="alert" { (message) } } }
}

pub struct Confirmation<'a> {
    pub title: &'a str,
    pub detail: Html,
    /// 送る先と、一緒に送る値
    pub action: &'a str,
    pub fields: &'a [(&'a str, &'a str)],
    pub button: &'a str,
    pub cancel: &'a str,
}

/// 取り消せない操作の前に、もう一度確かめるページ
pub fn confirm_page(user: &CurrentUser, confirmation: &Confirmation<'_>) -> Html {
    page(
        user,
        confirmation.title,
        "",
        html! {
            section .panel .pad {
                h1 { (confirmation.title) }
                (confirmation.detail)
                form .actions method="post" action=(confirmation.action) {
                    @for (name, value) in confirmation.fields {
                        input type="hidden" name=(name) value=(value);
                    }
                    button .button .danger { (confirmation.button) }
                    a .button .quiet href=(confirmation.cancel) { "やめる" }
                }
            }
        },
    )
}

pub fn account_path(account: &Account) -> String {
    format!("/{}", account.handle)
}

pub fn post_path(view: &PostView) -> String {
    format!("/{}/{}", view.author.handle, view.post.id.as_i64())
}

pub fn display_name(account: &Account) -> &str {
    match account.display_name.trim() {
        "" => &account.handle.username,
        name => name,
    }
}

pub fn avatar(account: &Account) -> Html {
    let initial = display_name(account)
        .chars()
        .chain(account.handle.username.chars())
        .find(|c| c.is_alphanumeric())
        .unwrap_or('?');
    let tone = format!("tone{}", account.id.as_i64().rem_euclid(6));
    html! {
        span .avatar .(tone) aria-hidden="true" {
            @match &account.avatar {
                Some(Avatar::Stored(file)) => img src={ "/media/" (file.key.as_str()) } alt="" loading="lazy";,
                Some(Avatar::Remote(url)) => img src=(url.as_str()) alt="" loading="lazy" referrerpolicy="no-referrer";,
                None => (initial),
            }
        }
    }
}

/// アイコン、表示名、ハンドルを横に並べた、プロフィールへのリンク
pub fn account_link(account: &Account) -> Html {
    html! {
        a .person href=(account_path(account)) {
            (avatar(account))
            span .names {
                bdi .name { (display_name(account)) }
                span .handle { (account.handle) }
            }
        }
    }
}

pub fn rich_text(text: &RichText) -> Html {
    html! {
        @for (part, kind) in text.segments() {
            @match kind {
                None => (part),
                Some(SpanKind::Link(url)) => a href=(url.as_str()) rel="nofollow noopener noreferrer" { (part) },
                Some(SpanKind::Mention(id)) => a href={ "/accounts/" (id.as_i64()) } { (part) },
            }
        }
    }
}

/// 時刻を、今からどれだけ前かで表す。古いものは日本時間の日付にする。
pub fn time(at: std::time::SystemTime) -> Html {
    let Ok(timestamp) = jiff::Timestamp::try_from(at) else {
        return html! {};
    };
    let local = jiff::tz::Offset::constant(9).to_datetime(timestamp);
    let minutes = at.elapsed().map_or(0, |elapsed| elapsed.as_secs() / 60);
    html! {
        time datetime=(timestamp) title=(local.strftime("%Y/%m/%d %H:%M")) {
            @match minutes {
                0 => "たった今",
                1..60 => { (minutes) "分前" },
                60..1440 => { (minutes / 60) "時間前" },
                1440..10080 => { (minutes / 1440) "日前" },
                _ => (local.strftime("%Y/%m/%d")),
            }
        }
    }
}

/// 一覧の続きへのリンク
pub fn older(path: &str, before: Option<i64>, label: &str) -> Html {
    html! {
        @if let Some(before) = before {
            p .older { a .button .quiet href={ (path) "?before=" (before) } { (label) } }
        }
    }
}

/// 返信先の投稿者のハンドルを、投稿の ID から引く
pub type ReplyTargets = std::collections::HashMap<PostId, Handle>;

pub fn timeline(
    user: &CurrentUser,
    entries: &[TimelineEntry],
    reply_targets: &ReplyTargets,
) -> Html {
    html! {
        @for entry in entries {
            (post(user, &entry.view, reply_targets, html! {
                @if let Some(account) = &entry.boosted_by {
                    p .reason {
                        (icon("boost"))
                        a href=(account_path(account)) { bdi { (display_name(account)) } }
                        span { "がブースト" }
                    }
                }
            }))
        }
    }
}

/// 一覧の中の投稿。`reason` には、投稿がここにある理由を書く。
pub fn post(
    user: &CurrentUser,
    view: &PostView,
    reply_targets: &ReplyTargets,
    reason: Html,
) -> Html {
    let path = post_path(view);
    // 幅は、全角の文字を 2、半角の文字を 1 と数える
    let is_longer = |text: &str, max_width: usize, max_lines: usize| {
        let width: usize = text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
        width > max_width || text.lines().count() > max_lines
    };
    let is_long = is_longer(view.post.body.text(), 900, 14)
        || view.post.attachments.iter().any(|attachment| {
            let (Attachment::Stored { description, .. } | Attachment::Remote { description, .. }) =
                attachment;
            is_longer(description, 200, 3)
        });
    html! {
        article .post #{ "p" (view.post.id.as_i64()) } {
            (reason)
            div .row {
                a .face href=(account_path(&view.author)) tabindex="-1" aria-hidden="true" { (avatar(&view.author)) }
                div .content {
                    div .byline {
                        a .names href=(account_path(&view.author)) {
                            bdi .name { (display_name(&view.author)) }
                            span .handle { (view.author.handle) }
                        }
                        @let visibility = view.post.visibility;
                        @if visibility != Visibility::Public {
                            @let label = visibility_label(visibility);
                            span .mark role="img" aria-label=(label) title=(label) {
                                (icon(if visibility == Visibility::Unlisted { "unlisted" } else { "lock" }))
                            }
                        }
                        a .when href=(path) { (time(view.post.published_at)) }
                    }
                    @if let Some(parent) = view.post.in_reply_to {
                        p .replying {
                            a href=(path) {
                                @match reply_targets.get(&parent) {
                                    Some(handle) => { (handle) " への返信" },
                                    None => "返信",
                                }
                            }
                        }
                    }
                    (body(view, is_long))
                    @if is_long { p .more { a href=(path) { "続きを読む" } } }
                    (post_actions(user, view))
                }
            }
        }
    }
}

/// 本文と添付。注意書きがあれば、開くまで隠す。
pub fn body(view: &PostView, is_clipped: bool) -> Html {
    let content = content(&view.post, is_clipped);
    html! {
        @if let Some(warning) = &view.post.warning {
            details {
                summary dir="auto" { (warning) }
                (content)
            }
        } @else {
            (content)
        }
    }
}

fn content(post: &Post, is_clipped: bool) -> Html {
    let attachments = post.attachments.iter().map(|attachment| match attachment {
        Attachment::Stored { file, description } => (
            file.format.kind(),
            format!("/media/{}", file.key.as_str()),
            description,
        ),
        Attachment::Remote {
            url,
            kind,
            description,
        } => (*kind, url.as_str().to_owned(), description),
    });
    let (images, others): (Vec<_>, Vec<_>) =
        attachments.partition(|(kind, ..)| *kind == AttachmentKind::Image);
    html! {
        @if !post.body.text().is_empty() {
            div .text .clipped[is_clipped] dir="auto" { (rich_text(&post.body)) }
        }
        @if !images.is_empty() {
            div .images .many[images.len() > 1] {
                @for (_, url, description) in &images {
                    @let alt = if description.is_empty() { "説明のない画像" } else { description };
                    figure {
                        a href=(url) rel="noopener noreferrer" { img src=(url) alt=(alt) loading="lazy" referrerpolicy="no-referrer"; }
                        @if !description.is_empty() {
                            figcaption .clipped[is_clipped] dir="auto" aria-hidden="true" { (description) }
                        }
                    }
                }
            }
        }
        @for (kind, url, description) in &others {
            a .outside href=(url) rel="nofollow noopener noreferrer" {
                (icon("external"))
                span {
                    @match kind {
                        AttachmentKind::Video => "動画を開く",
                        AttachmentKind::Audio => "音声を開く",
                        _ => "添付ファイルを開く",
                    }
                    @if !description.is_empty() { small dir="auto" { (description) } }
                }
            }
        }
        @if let (true, Some(url)) = (post.is_partial, &post.origin_url) {
            a .outside href=(url.as_str()) rel="nofollow noopener noreferrer" {
                (icon("external"))
                span {
                    "元の投稿を開く"
                    small { "投票など、ここでは表示できない内容があります" }
                }
            }
        }
    }
}

pub fn visibility_label(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Public => "公開",
        Visibility::Unlisted => "未収載",
        Visibility::Followers => "フォロワー限定",
        Visibility::Direct => "宛先だけ",
    }
}

/// 投稿への返信、ブースト、リアクションなどの操作
pub fn post_actions(user: &CurrentUser, view: &PostView) -> Html {
    let action = |name: &str| format!("/actions/posts/{}/{name}", view.post.id.as_i64());
    let count = |count: u64| html! { @if count > 0 { span .count { (count) } } };
    let like = view
        .reactions
        .iter()
        .find(|reaction| reaction.emoji.is_none());
    let liked = like.is_some_and(|like| like.by_viewer);
    let likes = like.map_or(0, |like| like.count);
    html! {
        @if view.reactions.iter().any(|reaction| reaction.emoji.is_some()) {
            div .reactions {
                @for reaction in &view.reactions {
                    @if let Some(emoji) = &reaction.emoji {
                        form method="post" action=(action(if reaction.by_viewer { "unreact" } else { "react" })) {
                            button .reaction name="emoji" value=(emoji.as_str()) aria-pressed=(reaction.by_viewer)
                                title=(if reaction.by_viewer { "リアクションを取り消す" } else { "同じ絵文字でリアクションする" }) {
                                span { (emoji.as_str()) " " (reaction.count) }
                            }
                        }
                    }
                }
            }
        }
        div .tools {
            a .tool href={ "/compose?reply_to=" (view.post.id.as_i64()) } title="返信する" aria-label="返信する" { (icon("reply")) }
            @if !view.post.visibility.is_open() {
                span .tool .off title="公開範囲を限った投稿はブーストできません" { (icon("boost")) }
            } @else {
                @let label = if view.boosted_by_viewer { "ブーストを取り消す" } else { "ブーストする" };
                form method="post" action=(action(if view.boosted_by_viewer { "unboost" } else { "boost" })) {
                    button .tool .boosted[view.boosted_by_viewer] title=(label) aria-label={ (label) "（" (view.boosts) "件）" } {
                        (icon("boost")) (count(view.boosts))
                    }
                }
            }
            @let label = if liked { "いいねを取り消す" } else { "いいねする" };
            form method="post" action=(action(if liked { "unreact" } else { "react" })) {
                button .tool .liked[liked] title=(label) aria-label={ (label) "（" (likes) "件）" } {
                    (icon("heart")) (count(likes))
                }
            }
            details .picker name="picker" {
                summary .tool title="絵文字でリアクションする" aria-label="絵文字でリアクションする" { (icon("smile")) }
                div .choices {
                    form .presets method="post" action=(action("react")) {
                        @for emoji in ["👍", "🎉", "😂", "😮", "😢", "🙏", "👀", "🔥"] {
                            button name="emoji" value=(emoji) { (emoji) }
                        }
                    }
                    form .free method="post" action=(action("react")) {
                        label for={ "e" (view.post.id.as_i64()) } { "ほかの絵文字" }
                        input id={ "e" (view.post.id.as_i64()) } name="emoji" required autocomplete="off";
                        button .button .quiet { "付ける" }
                    }
                }
            }
            @if view.post.author == user.account.id {
                a .tool href=(action("delete")) title="投稿を削除する" aria-label="投稿を削除する" { (icon("trash")) }
            } @else if let Some(url) = &view.post.origin_url {
                a .tool href=(url.as_str()) rel="nofollow noopener noreferrer" title="元の投稿を開く" aria-label="元の投稿を開く" { (icon("external")) }
            }
        }
    }
}

/// 投稿の書き出しだけを、投稿へのリンクとして見せる
pub fn excerpt(view: &PostView) -> Html {
    let text = match &view.post.warning {
        Some(warning) => warning,
        None => view.post.body.text(),
    };
    html! {
        a .excerpt href=(post_path(view)) dir="auto" {
            @if text.is_empty() {
                "画像の投稿"
            } @else {
                (text.chars().take(200).collect::<String>())
            }
        }
    }
}
