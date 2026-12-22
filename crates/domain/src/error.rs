use rust_decimal::Decimal;

#[derive(Debug, thiserror::Error)]
pub enum DomainError {
    #[error("banco de dados: {0}")]
    Database(#[from] sqlx::Error),

    #[error("migração: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    #[error("item {item_id} não encontrado")]
    ItemNotFound { item_id: String },

    #[error("custo fixo {fixed_cost_id} não encontrado")]
    FixedCostNotFound { fixed_cost_id: String },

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

    #[error("data inválida '{raw}' no campo {field}")]
    InvalidStoredDate { field: &'static str, raw: String },

    #[error("{field} inválido: '{raw}'")]
    InvalidUserDecimal { field: String, raw: String },

    #[error(
        "{field}: use vírgula para separar os decimais (ex.: 1234,56), não ponto — '{raw}' é ambíguo"
    )]
    AmbiguousDecimalSeparator { field: String, raw: String },

    #[error("valor inválido '{raw}' no campo {field}")]
    InvalidEnum { field: &'static str, raw: String },

    #[error("quantidade deve ser positiva, recebido {value}")]
    NonPositiveQuantity { value: Decimal },

    #[error("percentual inválido para {field}: {value}% (deve estar entre 0 e 100)")]
    InvalidPercentage { field: &'static str, value: Decimal },

    #[error("nenhum parâmetro de precificação ativo cadastrado")]
    NoActivePricingParameters,

    #[error("item {item_id} deve ser do tipo '{expected}' para esta operação")]
    WrongItemType { item_id: String, expected: &'static str },

    #[error("um componente da ficha técnica não pode ser o próprio item {item_id}")]
    RecipeSelfReference { item_id: String },

    #[error(
        "unidade do componente ({component_unit_id}) difere da unidade cadastrada do insumo {item_id} ({item_unit_id}); conversão de unidade ainda não é suportada"
    )]
    RecipeUnitMismatch {
        item_id: String,
        component_unit_id: i64,
        item_unit_id: i64,
    },

    #[error("já existe uma ficha técnica ativa para o item {item_id}")]
    RecipeAlreadyExists { item_id: String },

    #[error("valor de {field} não pode ser negativo: {value}")]
    NegativeValue { field: &'static str, value: Decimal },

    #[error("o campo {field} é obrigatório")]
    RequiredField { field: &'static str },

    #[error(
        "margem de contribuição não positiva: preço {price} não cobre o custo variável {variable_cost}"
    )]
    NonPositiveContributionMargin { price: Decimal, variable_cost: Decimal },

    #[error("forma de pagamento {payment_method_id} não encontrada ou inativa")]
    PaymentMethodNotFound { payment_method_id: i64 },

    #[error(
        "unidade de rendimento da ficha técnica ({yield_unit_id}) difere da unidade cadastrada do item {item_id} ({item_unit_id})"
    )]
    RecipeYieldUnitMismatch {
        item_id: String,
        yield_unit_id: i64,
        item_unit_id: i64,
    },

    #[error(
        "soma de percentuais (imposto + taxa de pagamento + margem alvo) deve ser menor que 100%, recebido {total}%"
    )]
    UnachievableMargin { total: Decimal },

    #[error("usuário ou senha inválidos")]
    InvalidCredentials,

    #[error("usuário '{username}' já existe")]
    UsernameTaken { username: String },

    #[error("já existe um item com {field} '{value}'")]
    DuplicateValue { field: &'static str, value: String },

    #[error("quantidade {value} não é compatível com a unidade {unit_code}, que não aceita fração")]
    FractionalQuantityNotAllowed { unit_code: String, value: Decimal },

    #[error("item '{item_name}' não pode ser desativado: usado na ficha técnica de '{used_by_name}'")]
    ItemInUseByRecipe { item_name: String, used_by_name: String },

    #[error("item {item_id} está inativo e não pode ser usado em uma nova ficha técnica")]
    InactiveItemInRecipe { item_id: String },

    #[error("senha fraca: {reason}")]
    WeakPassword { reason: &'static str },

    #[error("perfil '{role}' não tem permissão para '{action}'")]
    PermissionDenied { role: &'static str, action: &'static str },

    #[error("falha ao processar hash de senha: {0}")]
    PasswordHash(String),

    #[error("arquivo de backup inválido: {reason}")]
    InvalidBackupFile { reason: String },

    #[error("erro de E/S em '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("{field} inválido: {reason}")]
    InvalidArgument { field: &'static str, reason: &'static str },

    #[error("inicialização (bootstrap) só é permitida quando não há nenhum usuário cadastrado")]
    BootstrapRequiresEmptyUserTable,

    #[error("a conta inicial (bootstrap) deve ter o perfil 'dono'")]
    BootstrapRequiresOwnerRole,

    #[error("item '{item_name}' está inativo e não pode ser vendido")]
    InactiveItem { item_name: String },

    #[error("venda {order_id} não encontrada")]
    SaleOrderNotFound { order_id: String },

    #[error("item '{item_name}' ainda não tem preço de venda definido")]
    ItemWithoutPrice { item_name: String },
}

pub type DomainResult<T> = Result<T, DomainError>;
