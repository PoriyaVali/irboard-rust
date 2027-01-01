use crate::http::handlers::{
    admin_coupons, admin_orders, admin_products, admin_statistics, admin_support, admin_users, api_admin, api_guest,
    api_staff_mirror, api_user, node, user_account, user_media, user_shop, user_support,
};
use laravel::http::middleware::{LimitBody, Throttle};
use laravel::prelude::*;
use serde_json::json;

pub fn routes(route: &mut Router) {
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));
    route.get("/test", api_guest::api_test);
    route.get("/v1/test", api_guest::api_test);

    // Client & Subscription Feeds
    route.get("/v1/client/subscribe", node::subscribe);
    route.get("/v1/client/app/getConfig", node::app_config);
    route.get("/v1/client/app/getVersion", node::app_version);

    // Node Backend APIs (V2bX / UniProxy V1 + V2)
    for prefix in ["UniProxy", "uniProxy"] {
        route.any(&format!("/v1/server/{prefix}/config"), node::config);
        route.any(&format!("/v1/server/{prefix}/user"), node::users);
        route.any(&format!("/v1/server/{prefix}/alivelist"), node::alivelist);
        route
            .any(&format!("/v1/server/{prefix}/push"), node::push)
            .middleware(LimitBody::bytes(4 * 1024 * 1024));
        route
            .any(&format!("/v1/server/{prefix}/status"), node::status)
            .middleware(LimitBody::bytes(1024 * 1024));
        route
            .any(&format!("/v1/server/{prefix}/alive"), node::alive)
            .middleware(LimitBody::bytes(4 * 1024 * 1024));
    }
    for prefix in [
        "Deepbwork",
        "deepbwork",
        "TrojanTidalab",
        "trojanTidalab",
        "ShadowsocksTidalab",
        "shadowsocksTidalab",
    ] {
        route.any(&format!("/v1/server/{prefix}/user"), node::legacy);
        route
            .any(&format!("/v1/server/{prefix}/submit"), node::legacy)
            .middleware(LimitBody::bytes(4 * 1024 * 1024));
        if !prefix.eq_ignore_ascii_case("ShadowsocksTidalab") {
            route.any(&format!("/v1/server/{prefix}/config"), node::legacy);
        }
    }
    route.any("/v2/server/config", node::v2_config);

    // Guest APIs
    route.get("/v1/guest/comm/config", api_guest::guest_config);
    route.get("/v1/guest/comm/appConfig", api_guest::app_config);
    route.get("/v1/guest/exchange-rate", api_guest::exchange_rate);
    route.post("/v1/guest/telegram/webhook", api_guest::telegram_webhook);
    route.get("/v1/guest/telegram/auth", api_guest::telegram_sso_auth);
    for path in [
        "/v1/guest/payment/notify/{method}/{trade_no}",
        "/v1/guest/payment/notify/{method}/{uuid}/{trade_no}",
    ] {
        route.get(path, api_guest::payment_return);
        route.post(path, api_guest::payment_return);
    }

    // Passport Auth APIs
    route.post("/v1/passport/auth/register", api_guest::passport_register);
    route.post("/v1/passport/auth/login", api_guest::passport_login);
    route.get("/v1/passport/auth/token2Login", api_guest::passport_token2login);
    route.post("/v1/passport/auth/forget", api_guest::passport_forget);
    route.post(
        "/v1/passport/auth/getQuickLoginUrl",
        api_guest::passport_quick_login_url,
    );
    route.get("/v1/passport/auth/google/url", api_guest::google_auth_url);
    route.get("/v1/passport/auth/google/callback", api_guest::google_auth_callback);
    route.post("/v1/passport/auth/google/callback", api_guest::google_auth_callback);
    route.post(
        "/v1/passport/comm/sendEmailVerify",
        api_guest::passport_send_email_verify,
    );
    route.post("/v1/passport/comm/pv", api_guest::passport_pv);

    // Public User Utility Routes
    route
        .post("/v1/user/email-by-token", user_account::email_by_token)
        .middleware(Throttle::per_minute(10).bucket("email-by-token"));
    route.get("/v1/user/wallet/options", user_account::wallet_options);

    // Authenticated User APIs
    route.get("/v1/user/info", user_account::info);
    route.get("/v1/user/checkLogin", user_account::check_login);
    route.post("/v1/user/changePassword", user_account::change_password);
    route.post("/v1/user/update", user_account::update_preferences);
    route.get("/v1/user/getSubscribe", user_account::get_subscribe);
    route.get("/v1/user/resetSecurity", user_account::reset_security);
    route.get("/v1/user/unbindTelegram", user_account::unbind_telegram);
    route.get("/v1/user/getStat", user_account::get_stat);
    route.post("/v1/user/newPeriod", user_account::new_period);
    route.post("/v1/user/getQuickLoginUrl", api_guest::passport_quick_login_url);
    route.get("/v1/user/getActiveSession", user_account::active_sessions);
    route.post("/v1/user/removeActiveSession", user_account::remove_active_session);
    route.post("/v1/user/logout", user_account::logout);
    route.post("/v1/user/transfer", user_account::transfer_commission);
    route.post("/v1/user/redeemgiftcard", user_account::redeem_giftcard);
    route.get("/v1/user/reserved", user_account::reserved_plans);
    route.get("/v1/user/reserved-plans", user_account::reserved_plans);
    route.get("/v1/user/wallet/history", user_account::wallet_history);
    route.get("/v1/user/comm/config", api_user::comm_config);
    route.get("/v1/user/comm/getStripePublicKey", api_user::comm_stripe_pk);
    route.post("/v1/user/comm/getStripePublicKey", api_user::comm_stripe_pk_post);
    route.get("/v1/user/stat/getTrafficLog", user_account::traffic_log);
    route.get("/v1/user/stat/getDeviceLog", user_account::device_log);

    // User Plans & Custom Plans
    route.get("/v1/user/plan/fetch", user_shop::plan_fetch);
    route.get("/v1/user/plan/custom", api_user::plan_custom_catalogue);
    route.post("/v1/user/plan/custom/quote", api_user::plan_custom_quote);

    // User Orders & Card Payments
    route.post("/v1/user/order/save", api_user::order_save);
    route.post("/v1/user/order/saveGift", api_user::order_save_gift);
    route.post("/v1/user/order/saveCustom", api_user::order_save_custom);
    route.post("/v1/user/order/saveCustomGift", api_user::order_save_custom_gift);
    route.post("/v1/user/order/checkout", api_user::order_checkout);
    route.get("/v1/user/order/fetch", api_user::order_fetch);
    route.get("/v1/user/order/detail", api_user::order_detail);
    route.get("/v1/user/order/check", api_user::order_check);
    route.get("/v1/user/order/getPaymentMethod", api_user::payment_methods);
    route.post("/v1/user/order/cancel", api_user::order_cancel);
    route.get("/v1/user/card-payment/info", api_user::card_info);
    route.post("/v1/user/card-payment/claim", api_user::card_claim);
    route
        .post("/v1/user/card-payment/receipt", api_user::card_receipt)
        .middleware(LimitBody::bytes(4 * 1024 * 1024));
    route.post("/v1/user/card-payment/cancel", api_user::card_cancel);

    // User Coupons, Invites, Loyalty, Add-ons
    route.post("/v1/user/coupon/check", user_shop::coupon_check);
    route.get("/v1/user/invite/save", user_shop::invite_save);
    route.get("/v1/user/invite/fetch", user_shop::invite_fetch);
    route.get("/v1/user/invite/details", user_shop::invite_details);
    route.get("/v1/user/loyalty/info", api_user::loyalty_info);
    route.get("/v1/user/loyalty/history", api_user::loyalty_history);
    route.post("/v1/user/loyalty/redeem", api_user::loyalty_redeem);
    route.post("/v1/user/loyalty/pay", api_user::loyalty_pay);
    route.post("/v1/user/loyalty/unpay", api_user::loyalty_unpay);
    route.get("/v1/user/addon/list", user_shop::addon_list);
    route.post("/v1/user/addon/enable", user_shop::addon_enable);
    route.post("/v1/user/addon/disable", user_shop::addon_disable);
    route.get("/v1/user/addon/usage", user_shop::addon_usage);

    // User Products, AppStore, Music, Servers, Tickets, Notices, Knowledge, Telegram
    route.get("/v1/user/product/fetch", user_shop::product_fetch);
    route.post("/v1/user/product/order", user_shop::product_order);
    route.get("/v1/user/product/purchases", user_shop::product_purchases);
    route.get("/v1/user/product/delivery", user_shop::product_delivery);
    route.get("/v1/user/appstore/list", api_user::appstore_list);
    route.get("/v1/user/music/fetch", user_media::music_fetch);
    route.get("/v1/user/music/lyrics", user_media::music_lyrics);
    route.post("/v1/user/music/download", user_media::music_download);
    route.post("/v1/user/music/played", user_media::music_played);
    route.post("/v1/user/music/like", user_media::music_like);
    route.get("/v1/user/server/fetch", api_user::server_fetch);
    route.get("/v1/user/ticket/fetch", user_support::ticket_fetch);
    route.post("/v1/user/ticket/save", user_support::ticket_save);
    route.post("/v1/user/ticket/reply", user_support::ticket_reply);
    route.post("/v1/user/ticket/close", user_support::ticket_close);
    route.post("/v1/user/ticket/withdraw", user_support::ticket_withdraw);
    route.get("/v1/user/notice/fetch", user_support::notice_fetch);
    route.get("/v1/user/knowledge/fetch", user_support::knowledge_fetch);
    route.get("/v1/user/tutorial/fetch", user_support::tutorial_fetch);
    route.get("/v1/user/knowledge/getCategory", user_support::knowledge_categories);
    route.get("/v1/user/telegram/getBotInfo", api_user::telegram_bot_info);
    route.post("/v1/user/telegram/link", api_user::telegram_link);

    // Staff & Reseller APIs
    route.get("/v1/staff/ticket/fetch", admin_support::staff_ticket_fetch);
    route.post("/v1/staff/ticket/reply", admin_support::staff_ticket_reply);
    route.post("/v1/staff/ticket/close", admin_support::staff_ticket_close);
    route.get("/v1/staff/plan/fetch", api_staff_mirror::staff_plan_fetch);
    route.get("/v1/staff/notice/fetch", admin_support::staff_notice_fetch);
    route.get("/v1/staff/user/getUserInfoById", api_staff_mirror::staff_user_info);
    route.post("/v1/staff/user/update", api_staff_mirror::reseller_update_user);
    route.post("/v1/staff/user/ban", api_staff_mirror::staff_user_ban);
    route.post("/v1/staff/user/sendMail", api_staff_mirror::staff_user_send_mail);
    route.get("/v1/staff/reseller/dashboard", api_staff_mirror::reseller_dashboard);
    route.get("/v1/staff/reseller/user-list", api_staff_mirror::reseller_user_list);
    route.post("/v1/staff/reseller/create-user", api_staff_mirror::reseller_create_user);
    route.post("/v1/staff/reseller/assign-plan", api_staff_mirror::reseller_assign_plan);
    route.get("/v1/staff/reseller/plan-list", api_staff_mirror::staff_plan_fetch);
    route.post("/v1/staff/reseller/update-user", api_staff_mirror::reseller_update_user);
    route.get("/v1/staff/reseller/user-detail", api_staff_mirror::staff_user_info);
    route.get("/v1/staff/reseller/logs", api_staff_mirror::reseller_logs);

    // Iran Mirror Relay APIs
    route.get("/v1/mirror/export", api_staff_mirror::mirror_export);
    route.post("/v1/mirror/admin-verify", api_staff_mirror::mirror_admin_verify);
    route.get("/v1/mirror/music", user_media::mirror_music);
    route.get("/v1/mirror/apps", api_staff_mirror::mirror_apps);

    // Admin APIs (/v1/admin/*)
    route.get("/v1/admin/config/fetch", api_admin::config_fetch);
    route.post("/v1/admin/config/save", api_admin::config_save);
    route.get("/v1/admin/config/getEmailTemplate", api_admin::config_email_templates);
    route.get("/v1/admin/config/getThemeTemplate", api_admin::config_theme_templates);
    route.post("/v1/admin/config/testSendMail", api_admin::config_test_mail);
    route.post(
        "/v1/admin/config/setTelegramWebhook",
        api_admin::config_set_telegram_webhook,
    );
    route.get("/v1/admin/botSetting/fetch", api_admin::bot_setting_fetch);
    route.post("/v1/admin/botSetting/save", api_admin::bot_setting_save);
    route.get("/v1/admin/smartbot/get", api_admin::smartbot_get);
    route.post("/v1/admin/smartbot/save", api_admin::smartbot_save);
    route.get("/v1/admin/server-config/status", api_admin::server_config_status);
    route.post("/v1/admin/server-config/apply", api_admin::server_config_apply);
    route.get("/v1/admin/exchange-rate/current", api_admin::exchange_rate_current);
    route.post("/v1/admin/exchange-rate/refresh", api_admin::exchange_rate_refresh);

    // Admin Plans & Custom Plans
    route.get("/v1/admin/plan/fetch", api_admin::plan_fetch);
    route.post("/v1/admin/plan/save", api_admin::plan_save);
    route.post("/v1/admin/plan/update", api_admin::plan_update);
    route.post("/v1/admin/plan/drop", api_admin::plan_drop);
    route.post("/v1/admin/plan/sort", api_admin::plan_sort);
    route.get("/v1/admin/plan/custom/fetch", api_admin::plan_custom_fetch);
    route.post("/v1/admin/plan/custom/save", api_admin::plan_custom_save);
    route.post("/v1/admin/plan/custom/preview", api_admin::plan_custom_preview);

    // Admin Servers (all 26 protocols), Groups, Routes, Tunnels
    route.get("/v1/admin/server/protocols", api_admin::server_protocols);
    route.get("/v1/admin/server/manage/getNodes", api_admin::server_get_nodes);
    route.post("/v1/admin/server/manage/sort", api_admin::server_sort);
    route.get("/v1/admin/server/group/fetch", api_admin::server_group_fetch);
    route.post("/v1/admin/server/group/save", api_admin::server_group_save);
    route.post("/v1/admin/server/group/drop", api_admin::server_group_drop);
    route.get("/v1/admin/server/route/fetch", api_admin::server_route_fetch);
    route.post("/v1/admin/server/route/save", api_admin::server_route_save);
    route.post("/v1/admin/server/route/drop", api_admin::server_route_drop);
    route.post("/v1/admin/server/{proto}/{action}", api_admin::server_proto_action);
    route.get("/v1/admin/tunnel/status", api_admin::tunnel_status);
    route.post("/v1/admin/tunnel/register", api_admin::tunnel_register);
    route.post("/v1/admin/tunnel/save", api_admin::tunnel_register);
    route.post("/v1/admin/tunnel/toggle", api_admin::tunnel_toggle);
    route.post("/v1/admin/tunnel/unregister", api_admin::tunnel_unregister);

    // Admin Users, Staff, Loyalty, Extra Groups, Device Identity
    route.get("/v1/admin/user/fetch", admin_users::user_fetch);
    route.get("/v1/admin/user/getUserInfoById", admin_users::user_by_id);
    route.post("/v1/admin/user/update", admin_users::user_update);
    route.post("/v1/admin/user/generate", admin_users::user_generate);
    route.post("/v1/admin/user/ban", admin_users::user_ban);
    route.post("/v1/admin/user/delUser", admin_users::user_delete);
    route.post("/v1/admin/user/allDel", admin_users::user_bulk_delete);
    route.post("/v1/admin/user/setInviteUser", api_admin::user_set_invite);
    route.post("/v1/admin/user/resetSecret", admin_users::user_reset_secret);
    route.post("/v1/admin/user/dumpCSV", admin_users::user_dump_csv);
    route.post("/v1/admin/user/sendMail", admin_users::user_send_mail);
    route.post("/v1/admin/user/deleteReservedPlan", admin_users::user_delete_reserved);
    route.get("/v1/admin/user/loyalty/fetch", api_admin::user_loyalty_fetch);
    route.post("/v1/admin/user/loyalty/adjust", api_admin::user_loyalty_adjust);
    route.get("/v1/admin/user/group/fetch", api_admin::user_group_fetch);
    route.post("/v1/admin/user/group/save", api_admin::user_group_save);
    route.get("/v1/admin/group-pricing/fetch", api_admin::group_pricing_fetch);
    route.post("/v1/admin/group-pricing/save", api_admin::group_pricing_save);
    route.get("/v1/admin/group-pricing/usage", api_admin::group_pricing_usage);
    route.get("/v1/admin/staff/list", api_admin::staff_list);
    route.get("/v1/admin/staff/tree", api_admin::staff_tree);
    route.get("/v1/admin/staff/users", api_admin::staff_users);
    route.get("/v1/admin/device-identity/fetch", api_admin::device_identity_fetch);
    route.get("/v1/admin/device-identity/shared", api_admin::device_identity_shared);
    route.get("/v1/admin/device-identity/lookup", api_admin::device_identity_lookup);
    route.get(
        "/v1/admin/device-identity/networks",
        api_admin::device_identity_networks,
    );
    route.get("/v1/admin/device-identity/bans", api_admin::device_identity_bans);
    route.post("/v1/admin/device-identity/ban", api_admin::device_identity_ban);
    route.post("/v1/admin/device-identity/revert", api_admin::device_identity_revert);
    route.post("/v1/admin/device-identity/forget", api_admin::device_identity_forget);

    // Admin Orders, Payments, Card-to-Card, Coupons, Giftcards
    route.get("/v1/admin/order/fetch", admin_orders::order_fetch);
    route.post("/v1/admin/order/detail", admin_orders::order_detail);
    route.post("/v1/admin/order/assign", admin_orders::order_assign);
    route.post("/v1/admin/order/update", admin_orders::order_update);
    route.post("/v1/admin/order/paid", admin_orders::order_paid);
    route.post("/v1/admin/order/cancel", admin_orders::order_cancel);
    route.get("/v1/admin/payment/fetch", api_admin::payment_fetch);
    route.get("/v1/admin/payment/getPaymentMethods", api_admin::payment_methods_list);
    route.post("/v1/admin/payment/getPaymentForm", api_admin::payment_form);
    route.post("/v1/admin/payment/show", api_admin::payment_show);
    route.post("/v1/admin/payment/sort", api_admin::payment_sort);
    route.post("/v1/admin/payment/save", api_admin::payment_save);
    route.post("/v1/admin/payment/drop", api_admin::payment_drop);
    route.get("/v1/admin/payment/proxyCheck", api_admin::payment_proxy_check);
    route.get("/v1/admin/payment/health", api_admin::payment_health);
    route.post("/v1/admin/payment/checkPending", api_admin::payment_check_pending);
    route.get("/v1/admin/botChannel/fetch", api_admin::bot_channel_fetch);
    route.post("/v1/admin/botChannel/save", api_admin::bot_channel_save);
    route.post("/v1/admin/botChannel/drop", api_admin::bot_channel_drop);
    route.get("/v1/admin/card-payment/list", api_admin::card_list);
    route.get("/v1/admin/card-payment/detail", api_admin::card_detail);
    route.get("/v1/admin/card-payment/stats", api_admin::card_stats);
    route.get("/v1/admin/card-payment/receipt", api_admin::card_receipt_download);
    route.post("/v1/admin/card-payment/verify-full", api_admin::card_verify_full);
    route.post(
        "/v1/admin/card-payment/verify-different",
        api_admin::card_verify_different,
    );
    route.post("/v1/admin/card-payment/reject", api_admin::card_reject);
    route.get("/v1/admin/coupon/fetch", admin_coupons::coupon_fetch);
    route.post("/v1/admin/coupon/show", admin_coupons::coupon_show);
    route.post("/v1/admin/coupon/generate", admin_coupons::coupon_generate);
    route.post("/v1/admin/coupon/drop", admin_coupons::coupon_drop);
    route.get("/v1/admin/giftcard/fetch", admin_coupons::giftcard_fetch);
    route.post("/v1/admin/giftcard/generate", admin_coupons::giftcard_generate);
    route.post("/v1/admin/giftcard/drop", admin_coupons::giftcard_drop);

    // Admin Digital Products, AppStore, Music, Agents, Notices, Knowledge, Tickets
    route.get("/v1/admin/product/fetch", admin_products::fetch);
    route.post("/v1/admin/product/save", admin_products::save);
    route.post("/v1/admin/product/drop", admin_products::drop);
    route.get("/v1/admin/product/items", admin_products::items);
    route.post("/v1/admin/product/item/update", admin_products::item_update);
    route.post("/v1/admin/product/item/drop", admin_products::item_drop);
    route.post("/v1/admin/product/import", admin_products::import);
    route.get("/v1/admin/product/deliveries", admin_products::deliveries);
    route.post("/v1/admin/product/deliver", admin_products::deliver);
    route.get("/v1/admin/appstore/list", api_admin::appstore_list);
    route.post("/v1/admin/appstore/save-app", api_admin::appstore_save_app);
    route.post("/v1/admin/appstore/delete-app", api_admin::appstore_delete_app);
    route.post("/v1/admin/appstore/probe-url", api_admin::appstore_probe_url);
    route
        .post("/v1/admin/appstore/upload-app", api_admin::appstore_upload_app)
        .middleware(LimitBody::bytes(128 * 1024 * 1024));
    route.post("/v1/admin/appstore/save-banner", api_admin::appstore_save_banner);
    route.post("/v1/admin/appstore/delete-banner", api_admin::appstore_delete_banner);
    route.get("/v1/admin/music/fetch", api_admin::music_admin_fetch);
    route.get("/v1/admin/music/stats", api_admin::music_stats);
    route.post("/v1/admin/music/settings", api_admin::music_admin_settings);
    route.post("/v1/admin/music/section/save", api_admin::music_section_save);
    route.post("/v1/admin/music/section/sort", api_admin::music_section_sort);
    route.post("/v1/admin/music/section/drop", api_admin::music_section_drop);
    route.post("/v1/admin/music/section/tracks", api_admin::music_section_tracks);
    route.post("/v1/admin/music/track/save", api_admin::music_track_save);
    route.post("/v1/admin/music/track/stream", api_admin::music_track_stream);
    route.post("/v1/admin/music/track/probe", api_admin::music_track_probe);
    route.post("/v1/admin/music/track/change", api_admin::music_track_change);
    route.post("/v1/admin/music/track/drop", api_admin::music_track_drop);
    route.post("/v1/admin/music/upload/begin", api_admin::music_upload_begin);
    route
        .post("/v1/admin/music/upload/piece", api_admin::music_upload_piece)
        .middleware(LimitBody::bytes(4 * 1024 * 1024));
    route.post("/v1/admin/music/upload/finish", api_admin::music_upload_finish);
    route.post("/v1/admin/music/upload/cancel", api_admin::music_upload_cancel);
    route.get("/v1/admin/agent/fetch", api_admin::agent_fetch);
    route.get("/v1/admin/agent/items", api_admin::agent_items);
    route.post("/v1/admin/agent/settings", api_admin::agent_settings_save);
    route.get("/v1/admin/agent/model", api_admin::agent_model_status);
    route.post("/v1/admin/agent/model", api_admin::agent_model_update);
    route
        .post("/v1/admin/agent/inspectPackage", api_admin::agent_inspect_package)
        .middleware(LimitBody::bytes(8 * 1024 * 1024));
    route.post("/v1/admin/agent/source/save", api_admin::agent_source_save);
    route.post("/v1/admin/agent/source/drop", api_admin::agent_source_drop);
    route.post("/v1/admin/agent/source/test", api_admin::agent_source_test);
    route.post("/v1/admin/agent/source/run", api_admin::agent_source_run);
    route.post("/v1/admin/agent/item/accept", api_admin::agent_item_accept);
    route.post("/v1/admin/agent/item/refuse", api_admin::agent_item_refuse);
    route.post("/v1/admin/agent/item/again", api_admin::agent_item_again);
    route.get("/v1/admin/notice/fetch", admin_support::notice_fetch);
    route.post("/v1/admin/notice/show", admin_support::notice_show);
    route.post("/v1/admin/notice/save", admin_support::notice_save);
    route.post("/v1/admin/notice/update", admin_support::notice_save);
    route.post("/v1/admin/notice/drop", admin_support::notice_drop);
    route.get("/v1/admin/knowledge/fetch", admin_support::knowledge_fetch);
    route.get("/v1/admin/knowledge/getCategory", admin_support::knowledge_categories);
    route.post("/v1/admin/knowledge/show", admin_support::knowledge_show);
    route.post("/v1/admin/knowledge/sort", admin_support::knowledge_sort);
    route.post("/v1/admin/knowledge/save", admin_support::knowledge_save);
    route.post("/v1/admin/knowledge/drop", admin_support::knowledge_drop);
    route.get("/v1/admin/ticket/fetch", admin_support::ticket_fetch);
    route.post("/v1/admin/ticket/reply", admin_support::ticket_reply);
    route.post("/v1/admin/ticket/close", admin_support::ticket_close);

    // Admin Themes
    route.get("/v1/admin/theme/getThemes", api_admin::theme_get_themes);
    route.post("/v1/admin/theme/getThemeConfig", api_admin::theme_get_config);
    route.post("/v1/admin/theme/saveThemeConfig", api_admin::theme_save_config);

    // Admin Stats, Logs, Queues & System
    route.get("/v1/admin/stat/getOverride", admin_statistics::stat_override);
    route.get("/v1/admin/stat/getStat", admin_statistics::stat_override);
    route.get("/v1/admin/stat/getOrder", admin_statistics::stat_order);
    route.get("/v1/admin/stat/getServerTodayRank", admin_statistics::stat_server_today);
    route.get("/v1/admin/stat/getServerLastRank", admin_statistics::stat_server_last);
    route.get("/v1/admin/stat/getUserTodayRank", admin_statistics::stat_user_today);
    route.get("/v1/admin/stat/getUserLastRank", admin_statistics::stat_user_last);
    route.get("/v1/admin/stat/getStatUser", admin_statistics::stat_user_history);
    route.get("/v1/admin/stat/getRanking", admin_statistics::stat_ranking);
    route.get("/v1/admin/stat/getStatRecord", admin_statistics::stat_record);
    route.get("/v1/admin/server-traffic/top15", admin_statistics::server_traffic_top15);
    route.get("/v1/admin/server-traffic/top-users", admin_statistics::stat_user_today);
    route.get("/v1/admin/system/getSystemStatus", api_admin::system_status);
    route.get("/v1/admin/system/getSystemLog", api_admin::system_logs);
    route.post("/v1/admin/system/clearSystemLog", api_admin::system_clear_logs);
    route.get("/v1/admin/system/getMailLog", api_admin::system_mail_logs);
    route.get("/v1/admin/system/getLogFiles", api_admin::system_log_files);
    route.post("/v1/admin/system/clearCache", api_admin::system_clear_cache);
    route.get("/v1/admin/system/getQueueStats", api_admin::system_queue_stats);
    route.get("/v1/admin/system/getQueueWorkload", api_admin::system_queue_workload);
    route.get("/v1/admin/system/getQueueMasters", api_admin::system_queue_masters);
    route.get("/v1/admin/system/getNodePorts", api_admin::system_node_ports);
    route.post("/v1/admin/system/backup", api_admin::system_backup);
}
