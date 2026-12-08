mod db;
mod models;
mod routes;
mod scheduler;

use tower_http::cors::{Any, CorsLayer};

#[tokio::main]
async fn main() {
    if let Err(e) = db::init_db() {
        eprintln!("Failed to initialize database: {e}");
        std::process::exit(1);
    }

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = routes::api_router().layer(cors);

    let addr = "127.0.0.1:8080";
    println!("Rust Timetable Backend listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
