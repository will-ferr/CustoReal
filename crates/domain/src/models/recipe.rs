use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::error::{DomainError, DomainResult};
use crate::money::{parse_decimal, to_text};

#[derive(Debug, Clone)]
pub struct RecipeComponent {
    pub id: String,
    pub component_item_id: String,
    pub quantity: Decimal,
    pub unit_id: i64,
    pub loss_percent: Decimal,
}

#[derive(Debug, Clone)]
pub struct Recipe {
    pub id: String,
    pub item_id: String,
    pub yield_qty: Decimal,
    pub yield_unit_id: i64,
    pub components: Vec<RecipeComponent>,
}

pub struct NewComponent {
    pub component_item_id: String,
    pub quantity: Decimal,
    pub unit_id: i64,
    pub loss_percent: Decimal,
}

pub struct NewRecipe {
    pub item_id: String,
    pub yield_qty: Decimal,
    pub yield_unit_id: i64,
    pub components: Vec<NewComponent>,
}

/// Creates the recipe header and its components in a single transaction —
/// a recipe with no ingredients, or ingredients with no header, is never
/// visible to readers.
pub async fn create(pool: &SqlitePool, new_recipe: NewRecipe) -> DomainResult<Recipe> {
    let mut tx = pool.begin().await?;

    let recipe_id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO recipes (id, item_id, yield_qty, yield_unit_id) VALUES (?, ?, ?, ?)",
    )
    .bind(&recipe_id)
    .bind(&new_recipe.item_id)
    .bind(to_text(new_recipe.yield_qty))
    .bind(new_recipe.yield_unit_id)
    .execute(&mut *tx)
    .await?;

    let mut components = Vec::with_capacity(new_recipe.components.len());
    for component in new_recipe.components {
        let component_id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO recipe_components
                (id, recipe_id, component_item_id, quantity, unit_id, loss_percent)
            VALUES (?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&component_id)
        .bind(&recipe_id)
        .bind(&component.component_item_id)
        .bind(to_text(component.quantity))
        .bind(component.unit_id)
        .bind(to_text(component.loss_percent))
        .execute(&mut *tx)
        .await?;

        components.push(RecipeComponent {
            id: component_id,
            component_item_id: component.component_item_id,
            quantity: component.quantity,
            unit_id: component.unit_id,
            loss_percent: component.loss_percent,
        });
    }

    tx.commit().await?;

    Ok(Recipe {
        id: recipe_id,
        item_id: new_recipe.item_id,
        yield_qty: new_recipe.yield_qty,
        yield_unit_id: new_recipe.yield_unit_id,
        components,
    })
}

#[derive(sqlx::FromRow)]
struct RecipeHeaderRow {
    id: String,
    item_id: String,
    yield_qty: String,
    yield_unit_id: i64,
}

#[derive(sqlx::FromRow)]
struct RecipeComponentRow {
    id: String,
    component_item_id: String,
    quantity: String,
    unit_id: i64,
    loss_percent: String,
}

pub async fn find_by_item_id(pool: &SqlitePool, item_id: &str) -> DomainResult<Option<Recipe>> {
    let header = sqlx::query_as::<_, RecipeHeaderRow>(
        "SELECT id, item_id, yield_qty, yield_unit_id FROM recipes WHERE item_id = ? AND active = 1",
    )
    .bind(item_id)
    .fetch_optional(pool)
    .await?;

    let Some(header) = header else {
        return Ok(None);
    };

    let component_rows = sqlx::query_as::<_, RecipeComponentRow>(
        r#"
        SELECT id, component_item_id, quantity, unit_id, loss_percent
        FROM recipe_components WHERE recipe_id = ?
        "#,
    )
    .bind(&header.id)
    .fetch_all(pool)
    .await?;

    let mut components = Vec::with_capacity(component_rows.len());
    for row in component_rows {
        components.push(RecipeComponent {
            id: row.id,
            component_item_id: row.component_item_id,
            quantity: parse_decimal("recipe_component.quantity", &row.quantity)?,
            unit_id: row.unit_id,
            loss_percent: parse_decimal("recipe_component.loss_percent", &row.loss_percent)?,
        });
    }

    Ok(Some(Recipe {
        id: header.id,
        item_id: header.item_id,
        yield_qty: parse_decimal("recipe.yield_qty", &header.yield_qty)?,
        yield_unit_id: header.yield_unit_id,
        components,
    }))
}

impl Recipe {
    /// Fails loudly rather than silently falling back to the header's own
    /// `yield_qty` of zero, which would make every downstream cost division
    /// blow up as a divide-by-zero instead of a clear domain error.
    pub fn ensure_valid_yield(&self) -> DomainResult<()> {
        if self.yield_qty <= Decimal::ZERO {
            return Err(DomainError::NonPositiveQuantity {
                value: self.yield_qty,
            });
        }
        Ok(())
    }
}
