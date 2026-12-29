use super::{Store, api, catalog};
use axum::extract::Request;
use laravel::http::middleware::LimitBody;
use laravel::{Application, container::Inject, http::Response, routing::Router};

pub(super) fn application(store: Store) -> Application {
    let mut hosts = vec!["localhost".to_owned(), "127.0.0.1".into(), "[::1]".into()];
    if let Ok(url) = store.base.parse::<axum::http::Uri>()
        && let Some(host) = url.host()
        && !host.contains('*')
    {
        hosts.push(host.to_owned());
    }
    Application::configure()
        .with_middleware(move |middleware, _| {
            middleware.trust_hosts(hosts);
        })
        .with_services(move |container| {
            container.instance(store);
        })
        .with_routing(|routing, _| {
            routing.api(routes).health("/up");
        })
        .create()
}

async fn handle(store: Inject<Store>, request: Request) -> Response {
    respond(store, request, 32768).await
}

async fn receipt(store: Inject<Store>, request: Request) -> Response {
    respond(store, request, 3 * 1024 * 1024).await
}

async fn report(store: Inject<Store>, request: Request) -> Response {
    respond(store, request, 4 * 1024 * 1024).await
}

async fn respond(store: Inject<Store>, request: Request, limit: usize) -> Response {
    Response::from_http(api((*store).clone(), request, limit).await)
}

async fn mobile(store: Inject<Store>) -> Response {
    Response::from_http(catalog::mobile((*store).clone()).await)
}

fn routes(r: &mut Router) {
    r.get("/v1/guest/comm/appConfig", mobile);
    for path in ["/v2/server/config", "/v1/guest/payment/zibal"] {
        r.get(path, handle);
        r.post(path, handle).middleware(LimitBody::bytes(32768));
    }
    for action in ["receipt", "claim"] {
        r.post(&format!("/v1/user/card-payment/{action}"), receipt)
            .middleware(LimitBody::bytes(3 * 1024 * 1024));
    }
    for prefix in ["UniProxy", "uniProxy"] {
        for action in ["config", "user", "alivelist"] {
            r.get(&format!("/v1/server/{prefix}/{action}"), handle);
        }
        for action in ["status", "push", "alive"] {
            r.post(&format!("/v1/server/{prefix}/{action}"), report)
                .middleware(LimitBody::bytes(4 * 1024 * 1024));
        }
    }
    for name in [
        "user/telegram/getBotInfo",
        "user/unbindTelegram",
        "user/card-payment/info",
        "user/wallet/options",
        "user/wallet/history",
        "user/product/fetch",
        "user/product/purchases",
        "user/product/delivery",
        "user/appstore/list",
        "user/invite/save",
        "user/invite/fetch",
        "user/invite/details",
        "user/server/fetch",
        "user/stat/getDeviceLog",
        "user/knowledge/fetch",
        "user/knowledge/getCategory",
        "user/info",
        "user/checkLogin",
        "user/getStat",
        "user/stat/getTrafficLog",
        "user/resetSecurity",
        "user/getActiveSession",
        "user/comm/config",
        "user/getSubscribe",
        "user/plan/fetch",
        "user/order/fetch",
        "user/order/detail",
        "user/order/check",
        "user/order/getPaymentMethod",
        "user/ticket/fetch",
        "user/notice/fetch",
        "client/subscribe",
    ] {
        r.get(&format!("/v1/{name}"), handle);
    }
    for name in [
        "guest/telegram/webhook",
        "user/telegram/link",
        "passport/auth/forget",
        "passport/comm/sendEmailVerify",
        "passport/auth/register",
        "passport/auth/login",
        "user/changePassword",
        "user/update",
        "user/removeActiveSession",
        "user/card-payment/cancel",
        "user/product/order",
        "user/redeemgiftcard",
        "user/coupon/check",
        "user/logout",
        "user/order/save",
        "user/order/checkout",
        "user/order/cancel",
        "user/ticket/save",
        "user/ticket/reply",
        "user/ticket/close",
    ] {
        r.post(&format!("/v1/{name}"), handle)
            .middleware(LimitBody::bytes(32768));
    }
    for name in [
        "server/v2node/plans",
        "server/v2node/fetch",
        "card-payment/list",
        "card-payment/detail",
        "card-payment/stats",
        "product/fetch",
        "product/items",
        "product/deliveries",
        "appstore/list",
        "invite/fetch",
        "giftcard/fetch",
        "stat/getStat",
        "user/fetch",
        "user/getUserInfoById",
        "plan/fetch",
        "order/fetch",
        "ledger/fetch",
        "ticket/fetch",
        "notice/fetch",
        "knowledge/fetch",
        "knowledge/getCategory",
        "coupon/fetch",
        "audit/fetch",
    ] {
        r.get(&format!("/v1/admin/{name}"), handle);
    }
    for name in [
        "server/v2node/bind",
        "server/v2node/unbind",
        "server/v2node/update",
        "card-payment/verify-full",
        "card-payment/verify-different",
        "card-payment/reject",
        "product/save",
        "product/drop",
        "product/import",
        "product/item/update",
        "product/item/drop",
        "product/deliver",
        "appstore/save-app",
        "appstore/save-banner",
        "appstore/delete-app",
        "appstore/delete-banner",
        "invite/rate",
        "giftcard/generate",
        "giftcard/drop",
        "user/generate",
        "user/feed",
        "user/ban",
        "user/credit",
        "user/resetSecret",
        "plan/save",
        "plan/update",
        "plan/drop",
        "order/cancel",
        "ticket/reply",
        "ticket/close",
        "notice/save",
        "notice/drop",
        "knowledge/save",
        "knowledge/show",
        "knowledge/drop",
        "coupon/generate",
        "coupon/show",
    ] {
        r.post(&format!("/v1/admin/{name}"), handle)
            .middleware(LimitBody::bytes(32768));
    }
}
