use crate::http::handlers::{api_guest, auth, dashboard, shop, tickets, web_pages};
use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::http::middleware::Throttle;
use laravel::prelude::*;

pub fn routes(route: &mut Router) {
    // Public media stream redirect & legacy gateway notify path
    route.get("/music/t/{file}", api_guest::music_stream_redirect);
    route.post("/payment/notify/{method}/{uuid}", api_guest::payment_notify);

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

        // Digital Store, AppStore & Music
        route.get("/store", web_pages::store_show);
        route.post("/store/products/{id}/buy", web_pages::store_buy_product);

        // Invites, Loyalty, Giftcards & Add-ons
        route.get("/invites", web_pages::invites_show);
        route.post("/invites/generate", web_pages::invites_generate);
        route.post("/invites/transfer", web_pages::invites_transfer);
        route.post("/invites/redeem", web_pages::redeem_code);
        route.post("/invites/loyalty/redeem", web_pages::loyalty_redeem_web);
        route.post("/invites/addons/{id}/enable", web_pages::addon_enable_web);
        route.post("/invites/addons/{id}/disable", web_pages::addon_disable_web);

        // Account, Sessions, Telegram, Notices & Knowledge
        route.get("/account", web_pages::account_show);
        route.post("/account/password", web_pages::account_change_password);
        route.post("/account/auto-renewal", web_pages::account_toggle_auto_renewal);
        route.post("/account/telegram-code", web_pages::account_telegram_code);
        route.post("/account/sessions/{guid}/revoke", web_pages::account_revoke_session);

        // Reseller / Staff Panel
        route.get("/reseller", web_pages::reseller_show);
        route.post("/reseller/users", web_pages::reseller_create_user_web);
        route.post("/reseller/assign", web_pages::reseller_assign_web);

        // Full Admin Console
        route.get("/admin", web_pages::admin_show);
        route.post("/admin/notices", web_pages::admin_notice_create);
        route.post("/admin/knowledge", web_pages::admin_knowledge_create);
        route.post("/admin/groups", web_pages::admin_group_create);
        route.post("/admin/coupons", web_pages::admin_coupon_create);
        route.post("/admin/giftcards", web_pages::admin_giftcard_create);
        route.post("/admin/products", web_pages::admin_product_create);
        route.post("/admin/nodes", web_pages::admin_node_create);
        route.post("/admin/cards/{id}/approve", web_pages::admin_card_approve);
        route.post("/admin/cards/{id}/reject", web_pages::admin_card_reject_web);
        route.post("/admin/settings", web_pages::admin_setting_save);
        route.post("/admin/users/{id}/ban", web_pages::admin_user_toggle_ban);
        route.post("/admin/users/{id}/staff", web_pages::admin_user_toggle_staff);
    });
    route.fallback(async || laravel::abort(404));
}
