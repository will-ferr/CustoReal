# CustoReal

Aplicativo desktop offline-first para Windows voltado a pequenos negócios
(bares, lanchonetes, mercearias): controle de estoque, ficha técnica de
insumos, calculadora de preço recomendado e frente de venda — tudo rodando
local, sem depender de internet.

## Funcionalidades

- **Cadastro de produtos e insumos** — itens de revenda ou fabricados (com
  ficha técnica/receita), unidades de medida, código de barras.
- **Estoque** — entrada de compra, ajuste manual, lotes com validade,
  alertas de estoque baixo, histórico de movimentações.
- **Precificação** — custos fixos mensais, parâmetros de venda (imposto,
  perda padrão, margem alvo), cálculo de preço recomendado com
  break-even e simulação de margem.
- **Frente de venda** — carrinho, código de barras, escolha da forma de
  pagamento, cancelamento de venda com reversão de estoque.
- **Backup e restauração** — backup manual com retenção automática,
  cópias de segurança antes de cada restauração, auditoria de quem
  restaurou o quê. Os backups ficam em
  `%APPDATA%\com.custoreal.app\backups`, no mesmo disco do banco —
  **copie-os periodicamente para um pendrive ou serviço de nuvem**, já
  que um problema no disco ou no computador leva o banco e os backups
  locais juntos.
- **Segurança** — autenticação local com Argon2id, controle de acesso por
  papel (Dono, Gerente, Caixa, Estoque), log de auditoria para
  alterações de preço, ajuste manual de estoque e cancelamentos.

## Stack

- **Backend**: Rust + [Tauri 2](https://tauri.app/), [sqlx](https://github.com/launchbadge/sqlx) sobre SQLite (modo WAL), `rust_decimal` para todo valor monetário/quantidade (nunca `f64`).
- **Frontend**: React + TypeScript + Vite.
- **Banco**: SQLite local, um arquivo por instalação, em
  `%APPDATA%/com.custoreal.app` (Windows) ou o equivalente do sistema.

## Estrutura do projeto

```
crates/domain/     # Lógica de negócio pura (Rust), sem nada de Tauri/UI
  src/auth/         # Autenticação, papéis, permissões
  src/models/       # Itens, receitas, custos fixos, parâmetros de preço, unidades
  src/stock/        # Estoque: compras, vendas, ajustes, lotes
  src/sale/         # Frente de venda: finalização e cancelamento
  src/pricing/      # Motor de cálculo de preço recomendado
  src/backup/       # Backup e restauração do banco
  migrations/       # Migrações SQL (sqlx migrate)
  tests/            # Testes de integração

src-tauri/          # Camada Tauri: comandos IPC, DTOs, estado da aplicação
  src/commands/     # Um módulo por área (auth, items, stock, sale, pricing, backup)

src/                # Frontend React
  pages/            # Uma tela por página (Venda, Items, Estoque, Pricing, Configuracoes, ...)
  lib/               # Cliente da API (wrapper do invoke) e helpers de formatação
```

## Pré-requisitos

- [Node.js](https://nodejs.org/) 22.12+ (Node 20 saiu de suporte em abril de 2026)
- [Rust](https://rustup.rs/) (edição 2021)
- No Linux, as bibliotecas de desenvolvimento do WebKitGTK usadas pelo
  Tauri para renderizar a UI:
  ```
  sudo pacman -S webkit2gtk-4.1       # Arch
  sudo apt install libwebkit2gtk-4.1-dev  # Debian/Ubuntu
  ```
  No Windows, o Tauri usa o WebView2 (já vem com o Windows 11 e a maioria
  das instalações atualizadas do Windows 10) — nenhuma dependência extra
  de desenvolvimento é necessária.

## Rodando em desenvolvimento

```bash
npm install
npm run tauri dev
```

Isso sobe o Vite (frontend) e compila/roda o binário Tauri, com
hot-reload nos dois lados.

## Testes

```bash
cargo test --workspace     # suíte de testes do domínio
cargo clippy --workspace --all-targets
npx tsc --noEmit           # checagem de tipos do frontend
npm test                   # testes do frontend (Vitest) — src/**/*.test.ts
```

## Build de produção

```bash
npm run build              # build do frontend (tsc + vite build)
cargo build --release -p custoreal-app
```

Para gerar o instalador Windows (NSIS/MSI), use `npm run tauri build` em
uma máquina Windows (ou com o toolchain de cross-compilação e o NSIS
instalados) — isso ainda não foi testado neste repositório por falta de
ambiente Windows disponível durante o desenvolvimento.

## Convenções importantes

- Todo valor monetário ou de quantidade cruza a fronteira IPC como
  `String` (texto decimal), nunca como `number` — evita perda de
  precisão de ponto flutuante.
- Toda função de domínio que executa uma ação sensível (ajuste manual de
  estoque, cancelamento de venda, restauração de backup, ...) recebe o
  usuário autenticado e verifica a própria permissão — a UI só decide o
  que *mostrar*, nunca o que *permitir*.
- Nunca editar uma migração já aplicada — sempre criar uma nova
  (`sqlx` rastreia checksums das migrações existentes).
