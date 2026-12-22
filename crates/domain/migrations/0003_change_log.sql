-- Change log (outbox) — a generic, append-only ledger of "this row in this
-- table changed" for every business table, populated entirely by triggers
-- so no application code path can forget to record one.
--
-- This is deliberately *not* a sync protocol: it carries no snapshot of the
-- changed row's columns, no device/origin id, and no conflict-resolution
-- rule. It only answers "what changed, and in what order" — the minimum
-- any future sync design (a single till's cloud backup, several tills in
-- one store, or several stores reporting to a central dashboard) would
-- need as its own starting point, without this migration having to guess
-- which of those it will actually be. A future sync client reads the
-- current row by (table_name, row_id) itself when it needs the data, which
-- also means nothing sensitive (a password hash, a cost figure) ever ends
-- up duplicated into this table.
--
-- `sequence` is the cursor: autoincrement guarantees it is strictly
-- increasing and, per SQLite, never reused even if an old entry is later
-- pruned — so "everything after sequence N" is a cheap, correct query.
-- (Read it back via `change_log::latest_sequence`, which uses
-- `sqlite_sequence` rather than `MAX(sequence)` for exactly that reason —
-- see its own doc comment.)
--
-- Three things a future sync design will still need to work out, noted
-- here rather than guessed at now:
--   * This table has no pruning yet. A single sale alone already touches
--     half a dozen rows across sale_orders/sale_order_items/
--     stock_movements/items/item_lots/audit_log — a few hundred sales a
--     day adds up to a few hundred thousand change_log rows a year, all
--     carried in every future backup. Whatever eventually reads this
--     table will need its own retention rule (e.g. "delete everything up
--     to the sequence the sync server has already confirmed"), not an
--     arbitrary row-count cap here that could discard something nobody
--     has synced yet.
--   * Restoring an older backup rewinds `change_log` (and the
--     AUTOINCREMENT counter in `sqlite_sequence`) right along with every
--     other table. A sync client holding a cursor past the restored
--     point would then see *new* sequence numbers it has already
--     processed, now describing entirely different rows. Whatever design
--     eventually consumes this table will need its own way to detect
--     "this database's history was rewound" — e.g. a `db_instance_id`
--     regenerated on every restore (a natural fit for
--     `commands::backup::restore_backup`'s already-written
--     `restore_marker`) — and fall back to a full resync when it
--     changes, rather than trusting the sequence number alone.
CREATE TABLE change_log (
    sequence   INTEGER PRIMARY KEY AUTOINCREMENT,
    table_name TEXT NOT NULL,
    row_id     TEXT NOT NULL,
    operation  TEXT NOT NULL CHECK (operation IN ('insert', 'update', 'delete')),
    changed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_change_log_table_row ON change_log (table_name, row_id);

-- One INSERT/UPDATE/DELETE trigger per business table. `units_of_measure`
-- and `payment_methods` have an INTEGER row id rather than a TEXT UUID —
-- SQLite's type affinity converts it to TEXT on the way into `row_id`
-- without needing a cast here.

CREATE TRIGGER trg_change_log_users_insert AFTER INSERT ON users
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('users', NEW.id, 'insert');
END;

-- No separate trg_change_log_users_update here — see the block near the
-- bottom of this file that replaces trg_users_updated_at instead, and its
-- comment for why.

CREATE TRIGGER trg_change_log_users_delete AFTER DELETE ON users
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('users', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_units_of_measure_insert AFTER INSERT ON units_of_measure
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('units_of_measure', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_units_of_measure_update AFTER UPDATE ON units_of_measure
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('units_of_measure', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_units_of_measure_delete AFTER DELETE ON units_of_measure
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('units_of_measure', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_items_insert AFTER INSERT ON items
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('items', NEW.id, 'insert');
END;

-- No separate trg_change_log_items_update — see trg_items_updated_at's
-- replacement further down.

CREATE TRIGGER trg_change_log_items_delete AFTER DELETE ON items
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('items', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_item_lots_insert AFTER INSERT ON item_lots
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('item_lots', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_item_lots_update AFTER UPDATE ON item_lots
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('item_lots', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_item_lots_delete AFTER DELETE ON item_lots
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('item_lots', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_stock_movements_insert AFTER INSERT ON stock_movements
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('stock_movements', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_stock_movements_update AFTER UPDATE ON stock_movements
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('stock_movements', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_stock_movements_delete AFTER DELETE ON stock_movements
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('stock_movements', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_recipes_insert AFTER INSERT ON recipes
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('recipes', NEW.id, 'insert');
END;

-- No separate trg_change_log_recipes_update — see trg_recipes_updated_at's
-- replacement further down.

CREATE TRIGGER trg_change_log_recipes_delete AFTER DELETE ON recipes
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('recipes', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_recipe_components_insert AFTER INSERT ON recipe_components
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('recipe_components', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_recipe_components_update AFTER UPDATE ON recipe_components
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('recipe_components', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_recipe_components_delete AFTER DELETE ON recipe_components
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('recipe_components', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_payment_methods_insert AFTER INSERT ON payment_methods
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('payment_methods', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_payment_methods_update AFTER UPDATE ON payment_methods
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('payment_methods', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_payment_methods_delete AFTER DELETE ON payment_methods
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('payment_methods', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_fixed_costs_insert AFTER INSERT ON fixed_costs
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('fixed_costs', NEW.id, 'insert');
END;

-- No separate trg_change_log_fixed_costs_update — see
-- trg_fixed_costs_updated_at's replacement further down.

CREATE TRIGGER trg_change_log_fixed_costs_delete AFTER DELETE ON fixed_costs
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('fixed_costs', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_pricing_parameters_insert AFTER INSERT ON pricing_parameters
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('pricing_parameters', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_pricing_parameters_update AFTER UPDATE ON pricing_parameters
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('pricing_parameters', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_pricing_parameters_delete AFTER DELETE ON pricing_parameters
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('pricing_parameters', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_price_calculations_insert AFTER INSERT ON price_calculations
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('price_calculations', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_price_calculations_update AFTER UPDATE ON price_calculations
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('price_calculations', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_price_calculations_delete AFTER DELETE ON price_calculations
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('price_calculations', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_sale_orders_insert AFTER INSERT ON sale_orders
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('sale_orders', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_sale_orders_update AFTER UPDATE ON sale_orders
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('sale_orders', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_sale_orders_delete AFTER DELETE ON sale_orders
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('sale_orders', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_sale_order_items_insert AFTER INSERT ON sale_order_items
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('sale_order_items', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_sale_order_items_update AFTER UPDATE ON sale_order_items
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('sale_order_items', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_sale_order_items_delete AFTER DELETE ON sale_order_items
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('sale_order_items', OLD.id, 'delete');
END;

CREATE TRIGGER trg_change_log_audit_log_insert AFTER INSERT ON audit_log
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('audit_log', NEW.id, 'insert');
END;

CREATE TRIGGER trg_change_log_audit_log_update AFTER UPDATE ON audit_log
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('audit_log', NEW.id, 'update');
END;

CREATE TRIGGER trg_change_log_audit_log_delete AFTER DELETE ON audit_log
BEGIN
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('audit_log', OLD.id, 'delete');
END;

-- ─────────────── Logging updates on the four tables that auto-bump updated_at ───────────────
--
-- A plain, separate "AFTER UPDATE, log it" trigger (the shape used for
-- every other table above) does not work for `users`, `items`, `recipes`
-- and `fixed_costs`: each already has its own `trg_*_updated_at` trigger
-- (migration 0001) that, on a genuine application-level UPDATE, issues a
-- *second*, nested UPDATE on the same row just to bump `updated_at`. A
-- separate change-log trigger has no reliable way to tell those two
-- UPDATE statements apart — comparing `NEW.updated_at = OLD.updated_at`
-- looks like it would (the nested bump is the one that changes it), but
-- the two statements can land in the same millisecond, in which case the
-- bump computes a timestamp identical to the one already stored and the
-- comparison can no longer tell them apart, logging the same edit twice.
--
-- So instead of a separate trigger, the change-log INSERT is folded
-- directly into `trg_*_updated_at` itself, replacing it below. That
-- trigger's own WHEN guard still only matches the original, genuine
-- UPDATE (not its own nested bump) — SQLite's default
-- `recursive_triggers = OFF` guarantees a trigger's own nested statement
-- can never re-fire that same trigger, which is a hard guarantee, unlike
-- comparing timestamps.
--
-- That same `WHEN NEW.updated_at = OLD.updated_at` guard has a latent gap
-- of its own, left as-is rather than worked around: it assumes the
-- application never sets `updated_at` itself in the same statement as a
-- real column change — true of every call site today (nothing in
-- crates/domain sets it explicitly), but not something this trigger can
-- tell apart from its own nested bump if that ever changes (an importer,
-- or a sync client applying a remote row with its original timestamp).
-- Such an UPDATE would go completely unlogged — exactly the kind of gap
-- an outbox can't have — see `change_log_tests.rs`'s
-- `an_update_that_sets_updated_at_explicitly_is_not_logged_yet` for a
-- test that documents this and is meant to start failing (and get
-- fixed, not have its assertion flipped) the moment something relies on
-- that no longer being true.
DROP TRIGGER trg_items_updated_at;
CREATE TRIGGER trg_items_updated_at AFTER UPDATE ON items
FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE items SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = NEW.id;
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('items', NEW.id, 'update');
END;

DROP TRIGGER trg_recipes_updated_at;
CREATE TRIGGER trg_recipes_updated_at AFTER UPDATE ON recipes
FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE recipes SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = NEW.id;
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('recipes', NEW.id, 'update');
END;

DROP TRIGGER trg_fixed_costs_updated_at;
CREATE TRIGGER trg_fixed_costs_updated_at AFTER UPDATE ON fixed_costs
FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE fixed_costs SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = NEW.id;
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('fixed_costs', NEW.id, 'update');
END;

DROP TRIGGER trg_users_updated_at;
CREATE TRIGGER trg_users_updated_at AFTER UPDATE ON users
FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE users SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = NEW.id;
    INSERT INTO change_log (table_name, row_id, operation) VALUES ('users', NEW.id, 'update');
END;
