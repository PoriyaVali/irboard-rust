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
        route.post("/admin/notices/{id}/drop", web_pages::admin_notice_drop);
        route.post("/admin/knowledge", web_pages::admin_knowledge_create);
        route.post("/admin/knowledge/{id}/drop", web_pages::admin_knowledge_drop);
        route.post("/admin/groups", web_pages::admin_group_create);
        route.post("/admin/groups/{id}/drop", web_pages::admin_group_drop);
        route.post("/admin/routes", web_pages::admin_route_create);
        route.post("/admin/routes/{id}/drop", web_pages::admin_route_drop);
        route.post("/admin/tunnels", web_pages::admin_tunnel_register);
        route.post("/admin/tunnels/{id}/toggle", web_pages::admin_tunnel_toggle);
        route.post("/admin/tunnels/{id}/drop", web_pages::admin_tunnel_drop);
        route.post("/admin/coupons", web_pages::admin_coupon_create);
        route.post("/admin/coupons/{id}/drop", web_pages::admin_coupon_drop);
        route.post("/admin/giftcards", web_pages::admin_giftcard_create);
        route.post("/admin/giftcards/{id}/drop", web_pages::admin_giftcard_drop);
        route.post("/admin/payments", web_pages::admin_payment_create);
        route.post("/admin/payments/{id}/drop", web_pages::admin_payment_drop);
        route.post("/admin/payments/proxy-check", web_pages::admin_payment_proxy_check);
        route.post("/admin/payments/check-pending", web_pages::admin_payment_check_pending);
        route.post("/admin/products", web_pages::admin_product_create);
        route.post("/admin/products/stock", web_pages::admin_product_stock_import);
        route.post("/admin/deliveries/{id}/deliver", web_pages::admin_product_deliver);
        route.post("/admin/apps", web_pages::admin_app_create);
        route.post("/admin/apps/{id}/drop", web_pages::admin_app_drop);
        route.post("/admin/banners", web_pages::admin_banner_create);
        route.post("/admin/banners/{id}/drop", web_pages::admin_banner_drop);
        route.post("/admin/music/sections", web_pages::admin_music_section_create);
        route.post("/admin/music/stream", web_pages::admin_music_stream_create);
        route.post("/admin/music/tracks/{id}/drop", web_pages::admin_music_track_drop);
        route.post("/admin/agents/model", web_pages::admin_agent_model_update);
        route.post("/admin/agents/sources", web_pages::admin_agent_source_create);
        route.post("/admin/agents/sources/{id}/run", web_pages::admin_agent_source_run);
        route.post("/admin/agents/items/{id}/accept", web_pages::admin_agent_item_accept);
        route.post("/admin/agents/items/{id}/refuse", web_pages::admin_agent_item_refuse);
        route.post("/admin/bot-channels", web_pages::admin_bot_channel_create);
        route.post("/admin/bot-channels/{id}/drop", web_pages::admin_bot_channel_drop);
        route.post("/admin/devices/ban", web_pages::admin_device_ban);
        route.post("/admin/devices/bans/{id}/revert", web_pages::admin_device_revert);
        route.post("/admin/backup", web_pages::admin_backup_now);
        route.post("/admin/nodes", web_pages::admin_node_create);
        route.post("/admin/nodes/{id}/drop", web_pages::admin_node_drop);
        route.post("/admin/cards/{id}/approve", web_pages::admin_card_approve);
        route.post("/admin/cards/{id}/reject", web_pages::admin_card_reject_web);
        route.post("/admin/settings", web_pages::admin_setting_save);
        route.post("/admin/users/{id}/ban", web_pages::admin_user_toggle_ban);
        route.post("/admin/users/{id}/staff", web_pages::admin_user_toggle_staff);
    });
    route.fallback(async || laravel::abort(404));
}
