use crate::error::{DomainError, DomainResult};

/// The four operator profiles a small bar/lanchonete/mercearia actually
/// staffs: the owner, a manager they trust with the same reach, and two
/// narrower operational roles for whoever is working the till or the
/// stockroom day to day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Dono,
    Gerente,
    Caixa,
    Estoque,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Dono => "dono",
            Role::Gerente => "gerente",
            Role::Caixa => "caixa",
            Role::Estoque => "estoque",
        }
    }

    pub fn parse(raw: &str) -> DomainResult<Self> {
        match raw {
            "dono" => Ok(Role::Dono),
            "gerente" => Ok(Role::Gerente),
            "caixa" => Ok(Role::Caixa),
            "estoque" => Ok(Role::Estoque),
            other => Err(DomainError::InvalidEnum {
                field: "role",
                raw: other.to_string(),
            }),
        }
    }
}

/// Operations whose authorization actually needs deciding — day-to-day
/// reads and the sale/purchase flows any staff member performs are not
/// listed here because every role can do them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Setting an item's practiced sale price to something other than what
    /// the pricing engine recommends.
    OverridePrice,
    /// Changing an item's stock count by hand rather than through a
    /// purchase/sale (`stock::adjust_inventory`).
    AdjustStockManually,
    /// Voiding a sale that was already finalized.
    CancelSale,
    /// Creating/editing fixed costs or pricing parameters — the inputs the
    /// recommended-price calculation is built on.
    ManageCostsAndPricingParameters,
    /// Creating staff accounts and assigning roles.
    ManageUsers,
    /// Reports that expose cost/margin data, not just sales totals.
    ViewFinancialReports,
    /// Creating, editing, or deactivating catalog items. Includes flags
    /// like `track_stock`/`allow_negative_stock` — those don't just
    /// describe an item, they switch its stock control off, which is as
    /// consequential as a manual stock adjustment.
    ManageCatalog,
    /// Creating or listing database backups. Read-only with respect to the
    /// live data, so it sits with every other Dono/Gerente action rather
    /// than being reserved for the owner alone.
    ManageBackups,
    /// Restoring a backup — overwrites the entire live database, including
    /// everything written since that backup was taken. Kept owner-only,
    /// unlike [`Action::ManageBackups`]: a manager mistakenly restoring a
    /// stale snapshot can erase a whole shift's sales with no recipe-level
    /// undo, unlike anything else in this enum.
    RestoreBackup,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Action::OverridePrice => "override_price",
            Action::AdjustStockManually => "adjust_stock_manually",
            Action::CancelSale => "cancel_sale",
            Action::ManageCostsAndPricingParameters => "manage_costs_and_pricing_parameters",
            Action::ManageUsers => "manage_users",
            Action::ViewFinancialReports => "view_financial_reports",
            Action::ManageCatalog => "manage_catalog",
            Action::ManageBackups => "manage_backups",
            Action::RestoreBackup => "restore_backup",
        }
    }
}

impl Role {
    /// The owner can do anything. The manager has the same operational
    /// reach but cannot create accounts or assign roles — that stays with
    /// the owner. Cashier and stockroom roles are limited to their own
    /// floor operations and are explicitly kept out of cost/margin data,
    /// price overrides and cancellations, which is exactly the boundary
    /// the business asked for (owner/manager vs. till/stock operator).
    pub fn allows(self, action: Action) -> bool {
        match self {
            Role::Dono => true,
            Role::Gerente => !matches!(action, Action::ManageUsers | Action::RestoreBackup),
            Role::Caixa | Role::Estoque => false,
        }
    }

    /// Same as [`Role::allows`], but as a `Result` so a service layer can
    /// use `?` instead of hand-rolling the same `if` at every call site.
    pub fn require(self, action: Action) -> DomainResult<()> {
        if self.allows(action) {
            Ok(())
        } else {
            Err(DomainError::PermissionDenied {
                role: self.as_str(),
                action: action.as_str(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_can_do_everything() {
        for action in [
            Action::OverridePrice,
            Action::AdjustStockManually,
            Action::CancelSale,
            Action::ManageCostsAndPricingParameters,
            Action::ManageUsers,
            Action::ViewFinancialReports,
            Action::ManageCatalog,
            Action::ManageBackups,
            Action::RestoreBackup,
        ] {
            assert!(Role::Dono.allows(action));
        }
    }

    #[test]
    fn manager_can_do_everything_except_manage_users_and_restore_backup() {
        assert!(!Role::Gerente.allows(Action::ManageUsers));
        assert!(!Role::Gerente.allows(Action::RestoreBackup));
        assert!(Role::Gerente.allows(Action::OverridePrice));
        assert!(Role::Gerente.allows(Action::ViewFinancialReports));
        assert!(Role::Gerente.allows(Action::ManageBackups));
    }

    #[test]
    fn operational_roles_are_denied_every_listed_action() {
        for role in [Role::Caixa, Role::Estoque] {
            for action in [
                Action::OverridePrice,
                Action::AdjustStockManually,
                Action::CancelSale,
                Action::ManageCostsAndPricingParameters,
                Action::ManageUsers,
                Action::ViewFinancialReports,
                Action::ManageCatalog,
                Action::ManageBackups,
                Action::RestoreBackup,
            ] {
                assert!(!role.allows(action));
            }
        }
    }

    #[test]
    fn role_round_trips_through_its_string_form() {
        for role in [Role::Dono, Role::Gerente, Role::Caixa, Role::Estoque] {
            assert_eq!(Role::parse(role.as_str()).unwrap(), role);
        }
    }

    #[test]
    fn require_turns_a_denial_into_a_domain_error() {
        assert!(matches!(
            Role::Caixa.require(Action::OverridePrice),
            Err(DomainError::PermissionDenied { .. })
        ));
    }
}
