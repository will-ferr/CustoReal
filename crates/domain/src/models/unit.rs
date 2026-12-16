use sqlx::SqlitePool;

use crate::error::DomainResult;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UnitOfMeasure {
    pub id: i64,
    pub code: String,
    pub description: String,
    pub allows_fraction: bool,
}

pub async fn find_by_code(pool: &SqlitePool, code: &str) -> DomainResult<Option<UnitOfMeasure>> {
    let unit = sqlx::query_as::<_, UnitOfMeasure>(
        "SELECT id, code, description, allows_fraction FROM units_of_measure WHERE code = ?",
    )
    .bind(code)
    .fetch_optional(pool)
    .await?;

    Ok(unit)
}

/// The full reference list — small and effectively static (only ever
/// grown by a new migration), so a plain `list_all` with no pagination is
/// fine for however a cadastro screen wants to populate a unit picker.
pub async fn list_all(pool: &SqlitePool) -> DomainResult<Vec<UnitOfMeasure>> {
    let units = sqlx::query_as::<_, UnitOfMeasure>(
        "SELECT id, code, description, allows_fraction FROM units_of_measure ORDER BY code",
    )
    .fetch_all(pool)
    .await?;

    Ok(units)
}
