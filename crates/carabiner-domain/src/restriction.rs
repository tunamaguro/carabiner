use crate::{AccountId, Effects, Error, Event, Host, Rejection};

/// 利用者が、見たくない相手に設けた制限
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restriction {
    pub target: RestrictionTarget,
    pub kind: RestrictionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestrictionTarget {
    Account(AccountId),
    /// ホストと、そのサブドメインのすべてのアカウント
    Host(Host),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestrictionKind {
    /// 相手の投稿と通知を見ない。相手には何も起こらない。
    Mute,
    /// ミュートに加えて、互いのフォローを外し、相手に自分の投稿を見せない
    Block,
}

impl crate::Instance {
    /// 利用者 `account` が、相手をブロックかミュートする。すでに同じ制限があれば何もしない。
    pub async fn restrict(
        &self,
        account: AccountId,
        restriction: &Restriction,
    ) -> Result<(), Error> {
        if restriction.target == RestrictionTarget::Account(account) {
            return Err(Rejection::CannotRestrictSelf.into());
        }
        if let RestrictionTarget::Host(host) = &restriction.target
            && host.covers(&self.ports.host)
        {
            return Err(Rejection::InvalidHost.into());
        }
        let mut effects = Effects::default();
        if restriction.kind == RestrictionKind::Block {
            let follows = self
                .ports
                .store
                .find_follows_between(account, &restriction.target)
                .await?;
            effects.events.extend(follows.into_iter().map(|follow| {
                if follow.follower == account {
                    Event::FollowCancelled(follow)
                } else {
                    Event::FollowRejected(follow)
                }
            }));
        }
        self.ports
            .store
            .insert_restriction(account, restriction, effects)
            .await?;
        Ok(())
    }

    /// 利用者 `account` が、設けた制限を解く。外れたフォローは戻らない。
    pub async fn lift_restriction(
        &self,
        account: AccountId,
        restriction: &Restriction,
    ) -> Result<(), Error> {
        Ok(self
            .ports
            .store
            .delete_restriction(account, restriction)
            .await?)
    }

    pub async fn restrictions(&self, account: AccountId) -> Result<Vec<Restriction>, Error> {
        Ok(self.ports.store.list_restrictions(account).await?)
    }
}
