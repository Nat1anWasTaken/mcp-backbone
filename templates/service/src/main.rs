mod service;

use mcp_backbone::sqlx::migrate::Migrator;

use crate::service::{{service_name | pascal_case}}Service;

static MIGRATOR: Migrator = mcp_backbone::service_migrator!("./migrations");

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    mcp_backbone::App::new({{service_name | pascal_case}}Service::from_env()?)
        .outbox(true)
        .push(true)
        .migrations(&MIGRATOR)
        .serve()
        .await
}
