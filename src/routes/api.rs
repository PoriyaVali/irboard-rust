use crate::http::handlers::node;
use laravel::prelude::*;
use serde_json::json;

pub fn routes(route: &mut Router) {
    route.get("/v1/client/subscribe", node::subscribe);
    for prefix in ["UniProxy", "uniProxy"] {
        route.get(&format!("/v1/server/{prefix}/config"), node::config);
        route.get(&format!("/v1/server/{prefix}/user"), node::users);
        route.post(&format!("/v1/server/{prefix}/push"), node::push);
    }
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));
}
