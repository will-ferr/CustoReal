//! Integration tests for the change_log (outbox) triggers added in
//! migration 0003 and the thin read API in `change_log`.

use custoreal_domain::auth::{self, AuthenticatedUser, Role};
use custoreal_domain::models::{item, unit};
use custoreal_domain::{change_log, db};
use rust_decimal_macros::dec;

async fn bootstrap(pool: &sqlx::SqlitePool) -> AuthenticatedUser {
    auth::bootstrap_owner(
        pool,
        auth::NewUser {
            username: "dono".to_string(),
            password: "senha-bem-forte".to_string(),
            role: Role::Dono,
        },
    )
    .await
    .unwrap();
    auth::authenticate(pool, "dono", "senha-bem-forte").await.unwrap()
}

#[tokio::test]
async fn bootstrapping_an_owner_logs_an_insert_into_users() {
    let pool = db::connect_in_memory().await.unwrap();

    let before = change_log::latest_sequence(&pool).await.unwrap();
    assert_eq!(before, 0, "a fresh database has no changes recorded yet");

    let owner = bootstrap(&pool).await;

    let entries = change_log::changes_since(&pool, before, 10).await.unwrap();
    let users_insert = entries
        .iter()
        .find(|e| e.table_name == "users" && e.operation == "insert")
        .expect("bootstrap_owner must be logged as an insert into users");
    assert_eq!(users_insert.row_id, owner.id());
}

#[tokio::test]
async fn creating_and_updating_an_item_logs_both_operations_in_order() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let after = change_log::latest_sequence(&pool).await.unwrap();

    let unit_id = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let created = item::create(
        &pool,
        &owner,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Item de teste".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();

    item::update_basic_info(
        &pool,
        &owner,
        &created.id,
        item::ItemUpdate {
            name: "Item renomeado".to_string(),
            sku: None,
            barcode: None,
            min_stock_qty: dec!(0),
            track_stock: true,
            allow_negative_stock: false,
        },
    )
    .await
    .unwrap();

    let entries = change_log::changes_since(&pool, after, 10).await.unwrap();
    let item_entries: Vec<_> = entries.iter().filter(|e| e.row_id == created.id).collect();

    assert_eq!(item_entries.len(), 2, "one insert, one update — no more, no less");
    assert_eq!(item_entries[0].operation, "insert");
    assert_eq!(item_entries[1].operation, "update");
    assert!(
        item_entries[0].sequence < item_entries[1].sequence,
        "sequence must increase in the order the changes actually happened"
    );
}

#[tokio::test]
async fn deleting_a_row_logs_the_deleted_rows_own_id() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let after = change_log::latest_sequence(&pool).await.unwrap();

    // No domain function ever deletes an item outright (it's deactivated
    // instead) — this exercises the DELETE trigger directly, the same way
    // a future data-cleanup script or migration might.
    let unit_id = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let created = item::create(
        &pool,
        &owner,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Item a ser removido".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();

    sqlx::query("DELETE FROM items WHERE id = ?")
        .bind(&created.id)
        .execute(&pool)
        .await
        .unwrap();

    let entries = change_log::changes_since(&pool, after, 10).await.unwrap();
    let delete_entry = entries
        .iter()
        .find(|e| e.table_name == "items" && e.operation == "delete")
        .expect("the DELETE must be logged");
    assert_eq!(delete_entry.row_id, created.id);
}

/// Documents a known, currently-harmless gap rather than hiding it: the
/// four auto-bumping tables' change-log trigger only fires when
/// `NEW.updated_at = OLD.updated_at` (see migration 0003's own comment on
/// why). No call site in this crate ever sets `updated_at` itself today,
/// so this never happens in practice — but the moment one does (an
/// importer, a future sync client applying a remote row), this test
/// starts failing. Fix the trigger then; don't just flip this assertion.
#[tokio::test]
async fn an_update_that_sets_updated_at_explicitly_is_not_logged_yet() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let unit_id = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let created = item::create(
        &pool,
        &owner,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Item de teste".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();

    let before_update = change_log::latest_sequence(&pool).await.unwrap();

    sqlx::query("UPDATE items SET name = ?, updated_at = '2099-01-01T00:00:00.000Z' WHERE id = ?")
        .bind("Nome mudado por fora")
        .bind(&created.id)
        .execute(&pool)
        .await
        .unwrap();

    let entries = change_log::changes_since(&pool, before_update, 10).await.unwrap();
    assert!(
        entries.is_empty(),
        "known gap: an UPDATE that sets updated_at itself isn't logged — see this test's own doc comment"
    );
}

#[tokio::test]
async fn changes_since_excludes_everything_at_or_before_the_given_sequence() {
    let pool = db::connect_in_memory().await.unwrap();
    bootstrap(&pool).await;

    let cursor = change_log::latest_sequence(&pool).await.unwrap();
    assert!(cursor > 0, "bootstrapping an owner must have logged something by now");

    let entries = change_log::changes_since(&pool, cursor, 10).await.unwrap();
    assert!(entries.is_empty(), "nothing has changed since the cursor was taken");
}
