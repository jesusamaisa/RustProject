//! SQLite: denetim kaydı ve idempotency anahtarları.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS audit (
    id INTEGER PRIMARY KEY,
    at_ms INTEGER NOT NULL,
    agent TEXT NOT NULL,
    tool TEXT NOT NULL,
    arguments TEXT NOT NULL,
    outcome TEXT NOT NULL,
    detail TEXT,
    duration_ms INTEGER
);
CREATE TABLE IF NOT EXISTS idempotency (
    agent TEXT NOT NULL,
    key TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    state TEXT NOT NULL,
    response TEXT,
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (agent, key)
);
";

#[derive(Clone)]
pub struct Store(SqlitePool);

/// Bir idempotency anahtarının çağrı öncesi durumu.
#[derive(Debug, PartialEq)]
pub enum Claim {
    /// Anahtar yeni; çağrı yapılabilir.
    Fresh,
    /// Aynı istek daha önce tamamlandı; saklanan yanıt.
    Done(Value),
    /// Aynı anahtar, farklı istek.
    Mismatch,
    InProgress,
    /// Önceki deneme yarıda kesildi; araç çalışmış olabilir.
    Unknown,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Store {
    /// Veritabanını açar. Önceki çökmeden kalan yarım işler "bilinmiyor" yapılır.
    pub async fn open(path: &Path) -> sqlx::Result<Self> {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            // Güç kesintisinde bile onaylanmış denetim satırı kaybolmasın.
            .synchronous(SqliteSynchronous::Full);
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(opts)
            .await?;
        sqlx::raw_sql(SCHEMA).execute(&pool).await?;
        sqlx::raw_sql(
            "UPDATE audit SET outcome = 'interrupted' WHERE outcome = 'pending';
             UPDATE idempotency SET state = 'unknown' WHERE state = 'running';",
        )
        .execute(&pool)
        .await?;
        Ok(Self(pool))
    }

    pub async fn audit(
        &self,
        agent: &str,
        tool: &str,
        arguments: &Value,
        outcome: &str,
        detail: Option<&str>,
    ) -> sqlx::Result<i64> {
        let r = sqlx::query(
            "INSERT INTO audit (at_ms, agent, tool, arguments, outcome, detail)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(now_ms())
        .bind(agent)
        .bind(tool)
        .bind(arguments.to_string())
        .bind(outcome)
        .bind(detail)
        .execute(&self.0)
        .await?;
        Ok(r.last_insert_rowid())
    }

    pub async fn finish_audit(
        &self,
        id: i64,
        outcome: &str,
        detail: Option<&str>,
        duration_ms: i64,
    ) -> sqlx::Result<()> {
        sqlx::query("UPDATE audit SET outcome = ?, detail = ?, duration_ms = ? WHERE id = ?")
            .bind(outcome)
            .bind(detail)
            .bind(duration_ms)
            .bind(id)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    /// Anahtarı atomik olarak sahiplenir: eşzamanlı iki istekten yalnızca biri `Fresh` alır.
    pub async fn claim(&self, agent: &str, key: &str, hash: &str) -> sqlx::Result<Claim> {
        let inserted = sqlx::query(
            "INSERT INTO idempotency (agent, key, request_hash, state, at_ms)
             VALUES (?, ?, ?, 'running', ?) ON CONFLICT DO NOTHING",
        )
        .bind(agent)
        .bind(key)
        .bind(hash)
        .bind(now_ms())
        .execute(&self.0)
        .await?
        .rows_affected();
        if inserted == 1 {
            return Ok(Claim::Fresh);
        }
        let row = sqlx::query(
            "SELECT request_hash, state, response FROM idempotency WHERE agent = ? AND key = ?",
        )
        .bind(agent)
        .bind(key)
        .fetch_optional(&self.0)
        .await?;
        // Satır bu arada serbest bırakıldıysa istemci yeniden denesin.
        let Some(row) = row else {
            return Ok(Claim::InProgress);
        };
        let response: Option<String> = row.get("response");
        Ok(match (row.get::<String, _>("state").as_str(), response) {
            _ if row.get::<String, _>("request_hash") != hash => Claim::Mismatch,
            ("done", Some(r)) => serde_json::from_str(&r).map_or(Claim::Unknown, Claim::Done),
            ("running", _) => Claim::InProgress,
            _ => Claim::Unknown,
        })
    }

    pub async fn complete(&self, agent: &str, key: &str, response: &Value) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE idempotency SET state = 'done', response = ? WHERE agent = ? AND key = ?",
        )
        .bind(response.to_string())
        .bind(agent)
        .bind(key)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    pub async fn mark_unknown(&self, agent: &str, key: &str) -> sqlx::Result<()> {
        sqlx::query("UPDATE idempotency SET state = 'unknown' WHERE agent = ? AND key = ?")
            .bind(agent)
            .bind(key)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    /// Araç kesinlikle çalışmadı: anahtar yeniden kullanılabilir.
    pub async fn release(&self, agent: &str, key: &str) -> sqlx::Result<()> {
        sqlx::query("DELETE FROM idempotency WHERE agent = ? AND key = ?")
            .bind(agent)
            .bind(key)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    /// Tamamlanmış ve `max_age_ms`'den eski anahtarları siler; `unknown` olanlar kalır.
    pub async fn purge(&self, max_age_ms: i64) -> sqlx::Result<u64> {
        let r = sqlx::query("DELETE FROM idempotency WHERE state = 'done' AND at_ms < ?")
            .bind(now_ms() - max_age_ms)
            .execute(&self.0)
            .await?;
        Ok(r.rows_affected())
    }

    /// Sonuca göre denetim satırı sayıları.
    pub async fn outcomes(&self) -> sqlx::Result<Vec<(String, i64)>> {
        let rows =
            sqlx::query("SELECT outcome, COUNT(*) AS n FROM audit GROUP BY outcome ORDER BY 1")
                .fetch_all(&self.0)
                .await?;
        Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
    }

    /// Tüm denetim satırlarının maskelenmiş argümanları (test ve inceleme için).
    pub async fn arguments(&self) -> sqlx::Result<Vec<String>> {
        let rows = sqlx::query("SELECT arguments FROM audit ORDER BY id")
            .fetch_all(&self.0)
            .await?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    pub async fn close(&self) {
        self.0.close().await;
    }
}
