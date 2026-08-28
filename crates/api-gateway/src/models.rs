use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Request body for POST /auth/token. Dev-only: no password because there
/// is no user store yet — a real login lands with the Postgres rung.
#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    pub user_id: Uuid,
}

/// Response body for POST /auth/token.
#[derive(Debug, Serialize)]
pub struct TokenResponse {
    pub token: String,
}

/// Request body for POST /orders.
/// `price` is optional — absent for market orders.
/// No user_id: the caller's identity comes from the JWT, never the body.
#[derive(Debug, Deserialize)]
pub struct PlaceOrderRequest {
    pub symbol: String,
    pub side: String,
    pub order_type: String,
    pub price: Option<Decimal>,
    pub quantity: Decimal,
}

/// Response body for POST /orders — the client tracks fills via this id.
#[derive(Debug, Serialize)]
pub struct PlaceOrderResponse {
    pub order_id: Uuid,
}

#[derive(Debug, Serialize, Clone)]
pub struct MarketDataSnapshot {
    pub symbol: String,
    pub bids: Vec<(Decimal, Decimal)>,
    pub asks: Vec<(Decimal, Decimal)>,
}

#[derive(Debug, Serialize, Clone)]
pub struct ExecutionReport {
    pub user_id: Uuid,
    pub order_id: Uuid,
    pub price: Decimal,
    pub quantity: Decimal,
    pub side: ,
    pub fill_status: 
}
