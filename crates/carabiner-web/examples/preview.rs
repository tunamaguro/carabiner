//! 見た目を確かめるために、作り物のデータを入れた Web UI を <http://127.0.0.1:3000> で動かす
//!
//! 利用者は alice（管理者）、bob、carol で、パスワードはどれも `preview-password` である。
//! 引数に、他のサーバーの画像を配る URL を渡す。

use carabiner_activitypub::FederationStore;
use carabiner_domain::port::Follows;
use carabiner_domain::{
    Account, AccountId, Attachment, AttachmentKind, Avatar, Draft, Emoji, Handle, Post, PostId,
    RichText, Span, SpanKind, Visibility, WebUrl,
};

#[path = "../tests/support/mod.rs"]
mod support;

const PASSWORD: &str = "preview-password";

#[tokio::main]
async fn main() {
    let images = std::env::args()
        .nth(1)
        .unwrap_or("http://127.0.0.1:3100".to_owned());
    let store = support::store().await;
    let instance = support::instance("127.0.0.1:3000", store.clone());

    let (alice, generated) = instance.create_admin("alice").await.unwrap();
    instance
        .change_password(alice.id, &generated, PASSWORD)
        .await
        .unwrap();
    let mut members = Vec::new();
    for username in ["bob", "carol"] {
        let invite = instance.invite(alice.id).await.unwrap();
        instance
            .register(&invite.token, username, PASSWORD)
            .await
            .unwrap();
        members.push(instance.local_account(username).await.unwrap().id);
    }
    let [bob, carol] = members[..] else {
        unreachable!("two members were registered")
    };

    let url = |url: String| WebUrl::parse(&url).expect("must be a URL");
    let mut remotes = Vec::new();
    for (username, host, name, bio, avatar) in [
        (
            "yamada",
            "photo.example",
            "山田 花子",
            "山と海の写真を撮っています。週末は北アルプスにいることが多いです。",
            Some("face.png"),
        ),
        (
            "maximiliana_featherstonehaugh",
            "a-rather-long-server-name.example",
            "Maximiliana Featherstonehaugh, writer of extraordinarily long display names",
            "Long-form writer. She/her.",
            None,
        ),
        (
            "mallory",
            "evil.example",
            "<b>Mallory</b>\u{202e}drowssap <script>alert(1)</script>",
            "<img src=x onerror=alert(1)> javascript:alert(1)",
            Some("missing.png"),
        ),
        ("sato", "quiet.example", "佐藤", "承認制です。", None),
    ] {
        let id = AccountId::from_i64(1000 + i64::try_from(remotes.len()).unwrap());
        let page = format!("https://{host}/@{username}");
        let account = Account {
            id,
            handle: Handle {
                username: username.to_owned(),
                host: carabiner_domain::Host::parse(host),
            },
            display_name: name.to_owned(),
            bio: RichText::new(bio.to_owned(), Vec::new()),
            avatar: avatar.map(|file| Avatar::Remote(url(format!("{images}/{file}")))),
            approves_followers: false,
            suspended: false,
            origin_url: Some(url(page.clone())),
        };
        let actor = carabiner_activitypub::RemoteActor {
            uri: page.clone(),
            inbox: format!("{page}/inbox"),
            shared_inbox: None,
            followers: None,
            key_id: format!("{page}#key"),
            public_key: vec![1],
            fetched_at: std::time::SystemTime::now(),
        };
        store.save_actor(&account, &actor).await.unwrap();
        remotes.push(id);
    }
    let [yamada, max, mallory, sato] = remotes[..] else {
        unreachable!("four remote accounts were saved")
    };
    for followee in [yamada, max, mallory] {
        instance.follow(alice.id, followee).await.unwrap();
        let follow = store.find_follow(alice.id, followee).await.unwrap();
        let follow = follow.expect("the follow was saved");
        instance.receive_accept(follow.id, followee).await.unwrap();
    }
    for (follower, followee) in [(alice.id, bob), (bob, alice.id), (carol, alice.id)] {
        instance.follow(follower, followee).await.unwrap();
    }
    instance.follow(alice.id, sato).await.unwrap();
    instance.receive_follow(yamada, alice.id).await.unwrap();

    let minutes =
        |minutes: u64| std::time::SystemTime::now() - std::time::Duration::from_secs(minutes * 60);
    let receive = async |author, minutes_ago: u64, text: &str, edit: &dyn Fn(&mut Post)| {
        let published_at = minutes(minutes_ago);
        let id = published_at
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let mut post = Post {
            id: PostId::from_i64(i64::try_from(id).unwrap() << 16),
            author,
            body: RichText::new(text.to_owned(), Vec::new()),
            visibility: Visibility::Public,
            in_reply_to: None,
            mentions: Vec::new(),
            attachments: Vec::new(),
            is_partial: false,
            published_at,
            origin_url: Some(url(format!("https://remote.example/{id}"))),
        };
        edit(&mut post);
        instance.receive_post(&post).await.unwrap();
        post.id
    };
    let publish = async |author, text: &str, in_reply_to| {
        let draft = Draft {
            text: text.to_owned(),
            visibility: Visibility::Public,
            in_reply_to,
            attachments: Vec::new(),
        };
        instance.publish(author, draft).await.unwrap().id
    };
    let image = |file: &str, description: &str| Attachment::Remote {
        url: url(format!("{images}/{file}")),
        kind: AttachmentKind::Image,
        description: description.to_owned(),
    };

    for day in 0..25 {
        let text = format!("{day} 日目の記録。今日も天気がよかったので、川沿いを歩いた。");
        receive(yamada, 20_000 + day * 1500, &text, &|_| {}).await;
    }
    receive(max, 9000, &"unbroken".repeat(625), &|_| {}).await;
    let lines: Vec<String> = (1..=40).map(|line| format!("{line} 行目")).collect();
    receive(yamada, 3000, &lines.join("\n"), &|_| {}).await;
    receive(
        mallory,
        2000,
        "<script>alert(1)</script> <img src=x onerror=alert(1)>\n\u{202e}この行は右から左に見せかけている\u{202c}\njavascript:alert(1) https://example.com/",
        &|post| {
            let text = post.body.text().to_owned();
            let start = text.find("https").unwrap();
            let kind = SpanKind::Link(url("https://example.com/\"onclick=\"alert(1)".to_owned()));
            post.body = RichText::new(
                text.clone(),
                vec![Span {
                    start,
                    end: text.len(),
                    kind,
                }],
            );
            post.attachments = vec![image("wide.png", "<script>alert(2)</script>")];
        },
    )
    .await;
    receive(
        yamada,
        700,
        "夜明け前の稜線。風が強くて三脚が揺れたので、岩に体を預けて手持ちで撮りました。",
        &|post| {
            post.attachments = vec![image(
                "wide.png",
                "紫から橙に変わる空を背に、雪の残る稜線が黒く浮かび上がっている。手前には小さなテントが二つ並ぶ。",
            )];
        },
    )
    .await;
    receive(yamada, 600, "下山してからの写真も。", &|post| {
        post.attachments = vec![
            image("tall.png", "木漏れ日の登山道"),
            image("wide.png", ""),
            image("wide.png", "川にかかる吊り橋"),
            Attachment::Remote {
                url: url("https://photo.example/river.mp4".to_owned()),
                kind: AttachmentKind::Video,
                description: "川の音が入った 30 秒の動画".to_owned(),
            },
        ];
    })
    .await;
    let poll = receive(
        max,
        300,
        "Which of the following would you rather read about next? I keep going back and forth, and the drafts are piling up on my desk faster than I can finish them.",
        &|post| post.is_partial = true,
    )
    .await;
    let quiet = receive(
        yamada,
        90,
        "フォロワーだけに書きます。来月、引っ越すことになりました。",
        &|post| post.visibility = Visibility::Followers,
    )
    .await;
    let root = publish(
        alice.id,
        "carabiner の Web UI を作っている。JavaScript なしで、どこまで気持ちよく使えるようにできるだろうか。",
        None,
    )
    .await;
    let first = publish(
        bob,
        "読み込みが速いだけで、かなり気持ちいいと思う。@carol はどう？",
        Some(root),
    )
    .await;
    publish(
        carol,
        "同感。スマートフォンで片手で使えるとうれしいな。\n参考：https://example.com/articles/one-handed-design?from=thread",
        Some(first),
    )
    .await;
    receive(
        yamada,
        0,
        "通信が遅い山の中でも開けるのがありがたいです。",
        &|post| {
            post.in_reply_to = Some(first);
            post.mentions = vec![bob, alice.id];
        },
    )
    .await;
    publish(
        alice.id,
        "返信ありがとう。両方とも取り入れます。",
        Some(first),
    )
    .await;
    publish(bob, "@alice 明日の集まり、19 時からで大丈夫？", None).await;

    for account in [bob, carol, yamada] {
        instance
            .receive_reaction(account, root, None)
            .await
            .unwrap();
    }
    for (account, emoji) in [(bob, "🎉"), (max, "🎉"), (yamada, "🏔️")] {
        instance
            .receive_reaction(account, root, Emoji::parse(emoji))
            .await
            .unwrap();
    }
    instance.receive_boost(yamada, root).await.unwrap();
    instance.boost(bob, poll).await.unwrap();
    instance.react(alice.id, poll, None).await.unwrap();
    instance
        .react(alice.id, quiet, Emoji::parse("👀"))
        .await
        .unwrap();

    let router = carabiner_web::router(instance, "http://127.0.0.1:3000".to_owned());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000")
        .await
        .expect("cannot listen on port 3000");
    axum::serve(listener, router)
        .await
        .expect("the server stopped");
}
