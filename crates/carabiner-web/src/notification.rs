//! 通知の一覧

use axum::extract::{Query, State};
use carabiner_domain::{NotificationId, NotificationKind};
use maud::{Html, html};

use crate::{App, PAGE_SIZE, Page, PageError, Viewer, view};

pub async fn list(
    State(app): State<App>,
    Viewer(user): Viewer,
    Query(page): Query<Page>,
) -> Result<Html, PageError> {
    let before = page.before.map(NotificationId::from_i64);
    let mut notifications = app
        .instance
        .notifications(user.account.id, before, PAGE_SIZE + 1)
        .await?;
    let has_older = notifications.len() > PAGE_SIZE as usize;
    notifications.truncate(PAGE_SIZE as usize);
    let last = notifications.last().filter(|_| has_older);
    let reply_targets = crate::post::reply_targets(
        &app,
        &user,
        notifications.iter().filter_map(|view| view.post.as_ref()),
    )
    .await?;
    Ok(view::page(
        &user,
        "通知",
        "/notifications",
        html! {
            h1 .heading { "通知" }
            section .panel {
                @for view in &notifications {
                    @let is_reply = view.post.as_ref().and_then(|view| view.post.in_reply_to)
                        .is_some_and(|parent| reply_targets.get(&parent) == Some(&user.account.handle));
                    @let (mark, text) = match &view.notification.kind {
                        NotificationKind::Mentioned(_) if is_reply => ("reply", "からの返信".to_owned()),
                        NotificationKind::Mentioned(_) => ("reply", "からのメンション".to_owned()),
                        NotificationKind::Followed => ("user", "にフォローされました".to_owned()),
                        NotificationKind::Reacted(_, None) => ("heart", "がいいねしました".to_owned()),
                        NotificationKind::Reacted(_, Some(emoji)) => ("smile", format!("が {} でリアクションしました", emoji.as_str())),
                        NotificationKind::Boosted(_) => ("boost", "がブーストしました".to_owned()),
                    };
                    @let is_mention = matches!(view.notification.kind, NotificationKind::Mentioned(_));
                    @let reason = html! {
                        p .reason {
                            (view::icon(mark))
                            a href=(view::account_path(&view.actor)) { bdi { (view::display_name(&view.actor)) } }
                            span { (text) }
                        }
                    };
                    @if let (true, Some(post)) = (is_mention, &view.post) {
                        (view::post(&user, post, &reply_targets, reason))
                    } @else {
                        div .notice {
                            (reason)
                            div .row {
                                a .face href=(view::account_path(&view.actor)) tabindex="-1" aria-hidden="true" { (view::avatar(&view.actor)) }
                                div .content {
                                    p .byline {
                                        span .handle { (view.actor.handle) }
                                        span .when { (view::time(view.notification.id.created_at())) }
                                    }
                                    @if let Some(post) = &view.post { (view::excerpt(post)) }
                                }
                            }
                        }
                    }
                }
                @if notifications.is_empty() {
                    div .empty { p { (if before.is_some() { "これより古い通知はありません。" } else { "まだ通知はありません。フォロー、返信、いいね、ブーストを受けると、ここに並びます。" }) } }
                }
            }
            (view::older("/notifications", last.map(|view| view.notification.id.as_i64()), "もっと古い通知"))
        },
    ))
}
