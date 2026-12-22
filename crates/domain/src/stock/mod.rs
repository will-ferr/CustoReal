mod repository;

pub use repository::{
    adjust_inventory, list_movements, list_open_lots, receive_purchase, sell_item,
    AdjustmentRequest, ItemLot, PurchaseEntryRequest, SaleRequest, StockMovement,
};

/// Only for `sale::repository`, which needs to decrement several items
/// inside its own multi-line checkout transaction — see `sell_item_tx`'s
/// own doc comment.
pub(crate) use repository::sell_item_tx;
