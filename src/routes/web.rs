use crate::http::handlers::{auth, dashboard, shop, tickets};
use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::http::middleware::Throttle;
use laravel::prelude::*;

pub fn routes(route: &mut Router) {
    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/", auth::show);
        route.get("/register", auth::signup);
        route
            .post("/register", auth::register)
            .middleware(Throttle::per_minute(5));
        route.post("/login", auth::login);
    });
    route.middleware(Authenticate).group(|route| {
        route.get("/dashboard", dashboard::show);
        route.get("/shop", shop::show);
        route
            .post("/subscription/rotate", shop::rotate)
            .middleware(Throttle::per_minute(5));
        route.post("/plans", shop::publish);
        route.post("/plans/{id}/disable", shop::disable);
        route.post("/credit", shop::credit);
        route.post("/plans/{id}/order", shop::order);
        route.post("/orders/{id}/pay", shop::pay);
        route.post("/orders/{id}/cancel", shop::cancel);
        route.post("/logout", auth::logout);
        route
            .post("/tickets", tickets::open)
            .middleware(Throttle::per_minute(10));
        route.get("/tickets/{id}", tickets::show);
        route
            .post("/tickets/{id}/reply", tickets::reply)
            .middleware(Throttle::per_minute(20));
        route.post("/tickets/{id}/close", tickets::close);
    });
    route.fallback(async || laravel::abort(404));
}
