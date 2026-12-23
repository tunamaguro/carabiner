pub enum TransactionKind {
    /// トランザクション中で実行する
    InTx,
    /// 与えられたコネクションをそのまま使う
    Preserve,
}

pub struct Migration {
    pub query: std::borrow::Cow<'static, str>,
    pub name: std::borrow::Cow<'static, str>,
    pub tx_kind: TransactionKind,
}

// 同期でマイグレーションする
pub trait Migrator {
    type Error: std::error::Error + Send + Sync + 'static;
    fn migrate(&mut self, migrations: &[Migration]) -> Result<(), Self::Error>;
}

pub trait AsyncMigrator {
    type Error: std::error::Error + Send + Sync + 'static;
    fn migrate(
        &mut self,
        migrations: &[Migration],
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

