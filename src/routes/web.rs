use crate::http::handlers::{api_guest, auth, dashboard, shop, tickets, umi, user_media, web_pages};
use crate::http::middleware::HandleInertiaRequests;
use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::cookie::EncryptCookies;
use laravel::http::middleware::{PreventRequestForgery, Throttle};
use laravel::prelude::*;
use laravel::session::StartSession;

pub fn routes(route: &mut Router) {
    // Songs and their pictures are files anybody may keep: they come without a session and its cookies.
    route
        .without_middleware::<EncryptCookies>()
        .without_middleware::<StartSession>()
        .without_middleware::<PreventRequestForgery>()
        .without_middleware::<HandleInertiaRequests>()
        .group(|route| {
            route.get("/music/t/{file}", user_media::music_song);
            route.get("/music/c/{file}", user_media::music_picture);
        });
    // The numbers the admin page asks for
    route.get("/monitor/api/stats", api_guest::monitor_stats);
    for path in [
        "/payment/notify/{method}/{trade_no}",
        "/payment/notify/{method}/{uuid}/{trade_no}",
    ] {
        route.get(path, api_guest::payment_return);
        route
            .post(path, api_guest::payment_return)
            .without_middleware::<laravel::http::middleware::PreventRequestForgery>();
    }

    // Umi User & Admin entrypoints (falls back to React Inertia when `X-Inertia` or `frontend_theme=irboard`)
    route.get("/", umi::user_entry);
    route.get("/admin", umi::admin_entry);
    route.get("/assets/admin/umi-fa.js", umi::admin_umi_fa_alias);

    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/panel", auth::show);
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
        route.post("/invites/custom-order", web_pages::invites_custom_order_web);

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

        // Full React Inertia Admin Console (10 Tabs; protected & rewritten by SecurePathRewrite)
        route.get("/admin/react", web_pages::admin_show);
        route.post("/admin/cache/clear", web_pages::admin_cache_clear);
        route.post("/admin/logs/clear", web_pages::admin_logs_clear);
        route.post("/admin/logs/prune", web_pages::admin_logs_prune);
        route.post("/admin/exchange-rate/refresh", web_pages::admin_exchange_rate_refresh);
        route.post("/admin/config/test-mail", web_pages::admin_config_test_mail);
        route.post(
            "/admin/config/telegram-webhook",
            web_pages::admin_config_telegram_webhook,
        );
        route.post("/admin/settings", web_pages::admin_setting_save);
        route.post("/admin/settings/bulk", web_pages::admin_settings_bulk);
        route.post("/admin/smartbot", web_pages::admin_smartbot_save);
        route.post("/admin/backup", web_pages::admin_backup_now);

        // Plans & Custom Plan
        route.post("/admin/plans", web_pages::admin_plan_save);
        route.post("/admin/plans/custom", web_pages::admin_custom_plan_save);
        route.post("/admin/plans/{id}/toggle", web_pages::admin_plan_toggle);
        route.post("/admin/plans/{id}/drop", web_pages::admin_plan_drop);

        // Users & Staff
        route.get("/admin/users/export.csv", web_pages::admin_users_export_csv);
        route.post("/admin/users/generate", web_pages::admin_user_generate);
        route.post("/admin/users/{id}/update", web_pages::admin_user_update);
        route.post("/admin/users/{id}/loyalty", web_pages::admin_user_loyalty);
        route.post("/admin/users/{id}/reset-secret", web_pages::admin_user_reset_secret);
        route.post("/admin/users/{id}/ban", web_pages::admin_user_toggle_ban);
        route.post("/admin/users/{id}/staff", web_pages::admin_user_toggle_staff);
        route.post("/admin/users/{id}/admin", web_pages::admin_user_toggle_admin);
        route.post("/admin/users/{id}/mail", web_pages::admin_user_send_mail);
        route.post("/admin/users/{id}/drop", web_pages::admin_user_drop);

        // Nodes, Groups, Routes & Tunnels
        route.post("/admin/nodes", web_pages::admin_node_create);
        route.post("/admin/nodes/{id}/toggle", web_pages::admin_node_toggle);
        route.post("/admin/nodes/{id}/copy", web_pages::admin_node_copy);
        route.post("/admin/nodes/{id}/drop", web_pages::admin_node_drop);
        route.post("/admin/groups", web_pages::admin_group_create);
        route.post("/admin/groups/{id}/update", web_pages::admin_group_update);
        route.post("/admin/groups/{id}/drop", web_pages::admin_group_drop);
        route.post("/admin/routes", web_pages::admin_route_create);
        route.post("/admin/routes/{id}/drop", web_pages::admin_route_drop);
        route.post("/admin/tunnels", web_pages::admin_tunnel_register);
        route.post("/admin/tunnels/probe", web_pages::admin_tunnels_probe);
        route.post("/admin/tunnels/{id}/toggle", web_pages::admin_tunnel_toggle);
        route.post("/admin/tunnels/{id}/drop", web_pages::admin_tunnel_drop);

        // Finance, Orders, Cards, Gateways, Coupons & Giftcards
        route.post("/admin/orders/assign", web_pages::admin_order_assign);
        route.post("/admin/orders/{id}/paid", web_pages::admin_order_mark_paid);
        route.post("/admin/orders/{id}/cancel", web_pages::admin_order_cancel);
        route.get("/admin/cards/{id}/receipt", web_pages::admin_card_receipt);
        route.post("/admin/cards/{id}/approve", web_pages::admin_card_approve);
        route.post(
            "/admin/cards/{id}/verify-different",
            web_pages::admin_card_verify_different,
        );
        route.post("/admin/cards/{id}/reject", web_pages::admin_card_reject_web);
        route.post("/admin/payments", web_pages::admin_payment_save);
        route.post("/admin/payments/{id}/toggle", web_pages::admin_payment_toggle);
        route.post("/admin/payments/{id}/drop", web_pages::admin_payment_drop);
        route.post("/admin/payments/proxy-check", web_pages::admin_payment_proxy_check);
        route.post("/admin/payments/check-pending", web_pages::admin_payment_check_pending);
        route.post("/admin/coupons", web_pages::admin_coupon_create);
        route.post("/admin/coupons/{id}/toggle", web_pages::admin_coupon_toggle);
        route.post("/admin/coupons/{id}/drop", web_pages::admin_coupon_drop);
        route.post("/admin/giftcards", web_pages::admin_giftcard_create);
        route.post("/admin/giftcards/{id}/drop", web_pages::admin_giftcard_drop);

        // Digital Store, AppStore & Music
        route.post("/admin/products", web_pages::admin_product_create);
        route.post("/admin/products/{id}/drop", web_pages::admin_product_drop);
        route.post("/admin/products/stock", web_pages::admin_product_stock_import);
        route.post("/admin/deliveries/{id}/deliver", web_pages::admin_product_deliver);
        route.post("/admin/apps", web_pages::admin_app_create);
        route.post("/admin/apps/probe", web_pages::admin_apps_probe);
        route.post("/admin/apps/{id}/drop", web_pages::admin_app_drop);
        route.post("/admin/banners", web_pages::admin_banner_create);
        route.post("/admin/banners/{id}/drop", web_pages::admin_banner_drop);
        route.post("/admin/music/settings", web_pages::admin_music_settings_save);
        route.post("/admin/music/sections", web_pages::admin_music_section_create);
        route.post("/admin/music/sections/{id}/drop", web_pages::admin_music_section_drop);
        route.post(
            "/admin/music/sections/{id}/tracks",
            web_pages::admin_music_section_tracks,
        );
        route.post("/admin/music/stream", web_pages::admin_music_stream_create);
        route.post("/admin/music/tracks/{id}/drop", web_pages::admin_music_track_drop);

        // AI Agents
        route.post("/admin/agents/settings", web_pages::admin_agents_settings_save);
        route.post("/admin/agents/model", web_pages::admin_agent_model_update);
        route.post("/admin/agents/sources", web_pages::admin_agent_source_create);
        route.post("/admin/agents/sources/{id}/run", web_pages::admin_agent_source_run);
        route.post("/admin/agents/sources/{id}/test", web_pages::admin_agent_source_test);
        route.post("/admin/agents/sources/{id}/drop", web_pages::admin_agent_source_drop);
        route.post("/admin/agents/items/{id}/accept", web_pages::admin_agent_item_accept);
        route.post("/admin/agents/items/{id}/refuse", web_pages::admin_agent_item_refuse);
        route.post("/admin/agents/items/{id}/again", web_pages::admin_agent_item_again);

        // Content, Tickets, Bot Channels & Devices
        route.post("/admin/notices", web_pages::admin_notice_create);
        route.post("/admin/notices/{id}/toggle", web_pages::admin_notice_toggle);
        route.post("/admin/notices/{id}/drop", web_pages::admin_notice_drop);
        route.post("/admin/knowledge", web_pages::admin_knowledge_create);
        route.post("/admin/knowledge/{id}/toggle", web_pages::admin_knowledge_toggle);
        route.post("/admin/knowledge/{id}/drop", web_pages::admin_knowledge_drop);
        route.post("/admin/tickets/{id}/reply", web_pages::admin_ticket_reply);
        route.post("/admin/tickets/{id}/close", web_pages::admin_ticket_close);
        route.post("/admin/bot-channels", web_pages::admin_bot_channel_create);
        route.post("/admin/bot-channels/{id}/drop", web_pages::admin_bot_channel_drop);
        route.post("/admin/devices/ban", web_pages::admin_device_ban);
        route.post("/admin/devices/forget", web_pages::admin_device_forget);
        route.post("/admin/devices/bans/{id}/revert", web_pages::admin_device_revert);
    });
    route.fallback(async || laravel::abort(404));
}
