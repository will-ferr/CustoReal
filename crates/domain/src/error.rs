use rust_decimal::Decimal;

#[derive(Debug, thiserror::Error)]
pub enum DomainError {
    #[error("banco de dados: {0}")]
    Database(#[from] sqlx::Error),

    #[error("migração: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    #[error("item {item_id} não encontrado")]
    ItemNotFound { item_id: String },

    #[error("ficha técnica do item {item_id} não encontrada")]
    RecipeNotFound { item_id: String },

    #[error(
        "estoque insuficiente para o item {item_id}: disponível {available}, solicitado {requested}"
    )]
    InsufficientStock {
        item_id: String,
        available: Decimal,
        requested: Decimal,
    },

    #[error("valor decimal inválido '{raw}' no campo {field}")]
    InvalidDecimal { field: &'static str, raw: String },

    #[error("quantidade deve ser positiva, recebido {value}")]
    NonPositiveQuantity { value: Decimal },

    #[error("nenhum parâmetro de precificação ativo cadastrado")]
    NoActivePricingParameters,

    #[error(
        "soma de percentuais (imposto + taxa de pagamento + margem alvo) deve ser menor que 100%, recebido {total}%"
    )]
    UnachievableMargin { total: Decimal },
}

pub type DomainResult<T> = Result<T, DomainError>;
