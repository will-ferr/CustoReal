-- CustoReal — initial schema
-- Conventions:
--   * All money and quantity values are stored as decimal TEXT (e.g. "12.50"),
--     never REAL/FLOAT, to avoid floating-point rounding errors on currency.
--     The Rust domain layer parses/formats them via rust_decimal::Decimal —
--     no financial arithmetic happens in SQL.
--   * Timestamps are ISO-8601 UTC TEXT.
--   * Business entity primary keys are TEXT (UUID v4), except small, stable
--     reference tables (units_of_measure, payment_methods), which use
--     INTEGER AUTOINCREMENT.

-- Note: foreign_keys is enabled per-connection in db::connect, not here —
-- PRAGMA statements have no effect inside the transaction sqlx wraps
-- migrations in.

-- ───────────────────────────── Users & roles ─────────────────────────────

CREATE TABLE users (
    id            TEXT PRIMARY KEY,
    username      TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role          TEXT NOT NULL CHECK (role IN ('dono', 'gerente', 'caixa', 'estoque')),
    active        INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    created_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ───────────────────────────── Catalog ─────────────────────────────

CREATE TABLE units_of_measure (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    code           TEXT NOT NULL UNIQUE,          -- UN, KG, G, L, ML, CX...
    description    TEXT NOT NULL,
    allows_fraction INTEGER NOT NULL DEFAULT 1 CHECK (allows_fraction IN (0, 1))
);

-- Items: covers raw-material ingredients (insumo), resale grocery products
-- (revenda) and manufactured items (fabricado — dishes/combos with a recipe).
CREATE TABLE items (
    id                   TEXT PRIMARY KEY,
    sku                  TEXT UNIQUE,
    barcode              TEXT UNIQUE,
    name                 TEXT NOT NULL,
    item_type            TEXT NOT NULL CHECK (item_type IN ('insumo', 'revenda', 'fabricado')),
    unit_id              INTEGER NOT NULL REFERENCES units_of_measure (id),
    track_stock          INTEGER NOT NULL DEFAULT 1 CHECK (track_stock IN (0, 1)),
    allow_negative_stock INTEGER NOT NULL DEFAULT 0 CHECK (allow_negative_stock IN (0, 1)),
    min_stock_qty        TEXT NOT NULL DEFAULT '0',
    current_stock_qty    TEXT NOT NULL DEFAULT '0', -- cache; source of truth is stock_movements
    average_cost         TEXT NOT NULL DEFAULT '0',
    last_purchase_cost   TEXT NOT NULL DEFAULT '0',
    sale_price           TEXT NOT NULL DEFAULT '0', -- currently practiced sale price
    active               INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    created_at           TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at           TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_items_type ON items (item_type);
CREATE INDEX idx_items_active_name ON items (active, name);

-- Stock lots (expiry date control / FEFO consumption order).
CREATE TABLE item_lots (
    id          TEXT PRIMARY KEY,
    item_id     TEXT NOT NULL REFERENCES items (id),
    lot_code    TEXT,
    expiry_date TEXT,                                -- ISO-8601 date; NULL = no expiry
    quantity    TEXT NOT NULL,                        -- remaining balance in this lot
    unit_cost   TEXT NOT NULL,
    received_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_item_lots_item_expiry ON item_lots (item_id, expiry_date);

-- Stock movement ledger — append-only, never updated or deleted. This is the
-- source of truth; items.current_stock_qty is just a cache updated in the
-- same transaction as each movement (see crates/domain/src/stock).
CREATE TABLE stock_movements (
    id             TEXT PRIMARY KEY,
    item_id        TEXT NOT NULL REFERENCES items (id),
    lot_id         TEXT REFERENCES item_lots (id),
    movement_type  TEXT NOT NULL CHECK (movement_type IN (
        'entrada_compra', 'saida_venda', 'ajuste_positivo', 'ajuste_negativo',
        'perda', 'producao_consumo', 'producao_entrada'
    )),
    quantity       TEXT NOT NULL,                     -- always positive; direction = movement_type
    unit_cost      TEXT NOT NULL,
    reference_type TEXT,                              -- 'sale_order', 'manual', 'purchase'...
    reference_id   TEXT,
    note           TEXT,
    created_by     TEXT REFERENCES users (id),
    created_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_stock_movements_item_created ON stock_movements (item_id, created_at);
CREATE INDEX idx_stock_movements_reference ON stock_movements (reference_type, reference_id);

-- ───────────────────────────── Recipes (ficha técnica) ─────────────────────────────

-- Header of the recipe/technical sheet for a 'fabricado' item.
CREATE TABLE recipes (
    id            TEXT PRIMARY KEY,
    item_id       TEXT NOT NULL REFERENCES items (id),
    yield_qty     TEXT NOT NULL DEFAULT '1',
    yield_unit_id INTEGER NOT NULL REFERENCES units_of_measure (id),
    active        INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    created_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- Only one ACTIVE recipe per item at a time — deactivating one and creating
-- a replacement is how a recipe is "edited", keeping old calculations
-- (price_calculations) pointing at the recipe version that was actually
-- active when they ran. Inactive rows for the same item_id are allowed to
-- pile up, which a plain UNIQUE constraint on the column would forbid.
CREATE UNIQUE INDEX ux_recipes_item_active ON recipes (item_id) WHERE active = 1;

-- Ingredients that make up the recipe, each with an individual prep-loss
-- percentage (e.g. peeling/evaporation), on top of the general loss/shrinkage
-- rate defined in pricing_parameters.
CREATE TABLE recipe_components (
    id                 TEXT PRIMARY KEY,
    recipe_id          TEXT NOT NULL REFERENCES recipes (id),
    component_item_id  TEXT NOT NULL REFERENCES items (id),
    quantity           TEXT NOT NULL,
    unit_id            INTEGER NOT NULL REFERENCES units_of_measure (id),
    loss_percent       TEXT NOT NULL DEFAULT '0'
);

CREATE INDEX idx_recipe_components_recipe ON recipe_components (recipe_id);

-- ───────────────────────────── Pricing ─────────────────────────────

CREATE TABLE payment_methods (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL UNIQUE,
    fee_percent TEXT NOT NULL DEFAULT '0',
    active      INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1))
);

CREATE TABLE fixed_costs (
    id             TEXT PRIMARY KEY,
    name           TEXT NOT NULL,
    category       TEXT NOT NULL CHECK (category IN (
        'aluguel', 'folha', 'energia', 'agua', 'servicos', 'outros'
    )),
    monthly_amount TEXT NOT NULL,
    active         INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    effective_from TEXT NOT NULL,
    effective_to   TEXT,
    created_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_fixed_costs_active ON fixed_costs (active);

-- Sale parameters, versioned over time (never UPDATEd in place — a parameter
-- change inserts a new row and deactivates the previous one, so historical
-- calculations in price_calculations stay auditable).
CREATE TABLE pricing_parameters (
    id                          TEXT PRIMARY KEY,
    tax_percent                 TEXT NOT NULL DEFAULT '0',
    default_loss_percent        TEXT NOT NULL DEFAULT '0',
    target_margin_percent       TEXT NOT NULL,
    estimated_monthly_sales_qty TEXT NOT NULL,
    default_payment_method_id   INTEGER REFERENCES payment_methods (id),
    effective_from              TEXT NOT NULL,
    active                      INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    created_at                  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- At most one active parameter set at any time — set_active() deactivates
-- the previous row and inserts the new one in the same transaction, but this
-- index is what actually guarantees it against any other write path.
CREATE UNIQUE INDEX ux_pricing_parameters_active ON pricing_parameters (active) WHERE active = 1;

-- History/audit trail of every recommended-price calculation ever run.
CREATE TABLE price_calculations (
    id                     TEXT PRIMARY KEY,
    item_id                TEXT NOT NULL REFERENCES items (id),
    calculated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    direct_unit_cost       TEXT NOT NULL,
    fixed_cost_allocated   TEXT NOT NULL,
    loss_cost              TEXT NOT NULL,
    tax_percent            TEXT NOT NULL,
    payment_fee_percent    TEXT NOT NULL,
    target_margin_percent  TEXT NOT NULL,
    recommended_price      TEXT NOT NULL,
    practiced_price        TEXT NOT NULL,
    -- NULL when the item has no practiced price yet (sale_price defaults to
    -- '0', which is not a real price to simulate a margin against) — the
    -- recommended price is still computed and recorded in that case.
    real_margin_percent    TEXT,
    params_snapshot_json   TEXT NOT NULL
);

CREATE INDEX idx_price_calculations_item ON price_calculations (item_id, calculated_at);

-- ───────────────────────────── Sales (foundation for Phase 3) ─────────────────────────────

CREATE TABLE sale_orders (
    id                 TEXT PRIMARY KEY,
    status             TEXT NOT NULL CHECK (status IN ('aberto', 'finalizado', 'cancelado')),
    payment_method_id  INTEGER REFERENCES payment_methods (id),
    total_amount       TEXT NOT NULL DEFAULT '0',
    opened_by          TEXT REFERENCES users (id),
    opened_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    closed_at          TEXT
);

CREATE TABLE sale_order_items (
    id             TEXT PRIMARY KEY,
    sale_order_id  TEXT NOT NULL REFERENCES sale_orders (id),
    item_id        TEXT NOT NULL REFERENCES items (id),
    quantity       TEXT NOT NULL,
    unit_price     TEXT NOT NULL,
    total_price    TEXT NOT NULL
);

CREATE INDEX idx_sale_order_items_order ON sale_order_items (sale_order_id);

-- ───────────────────────────── Audit trail ─────────────────────────────

CREATE TABLE audit_log (
    id             TEXT PRIMARY KEY,
    user_id        TEXT REFERENCES users (id),
    action         TEXT NOT NULL,            -- e.g. 'price_override', 'manual_stock_adjustment', 'sale_cancelled'
    entity_type    TEXT NOT NULL,
    entity_id      TEXT NOT NULL,
    old_value_json TEXT,
    new_value_json TEXT,
    created_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_audit_log_entity ON audit_log (entity_type, entity_id);

-- ───────────────────────────── Timestamp maintenance ─────────────────────────────

-- Auto-bumps updated_at on every UPDATE, so call sites never have to
-- remember to set it themselves. The WHEN guard only skips the bump if the
-- caller explicitly wrote a new updated_at value in the same statement, and
-- (with SQLite's default recursive_triggers = OFF) the UPDATE inside the
-- trigger body does not re-fire this trigger.
CREATE TRIGGER trg_items_updated_at AFTER UPDATE ON items
FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE items SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = NEW.id;
END;

CREATE TRIGGER trg_recipes_updated_at AFTER UPDATE ON recipes
FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE recipes SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = NEW.id;
END;

CREATE TRIGGER trg_fixed_costs_updated_at AFTER UPDATE ON fixed_costs
FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE fixed_costs SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = NEW.id;
END;

CREATE TRIGGER trg_users_updated_at AFTER UPDATE ON users
FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE users SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = NEW.id;
END;
