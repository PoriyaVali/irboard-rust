use laravel::{model::model, time::Timestamp};

#[model]
pub struct Notice {
    pub id: u64,
    pub title: String,
    pub content: String,
    pub img_url: Option<String>,
    pub tags: String,
    pub show: bool,
    pub target_email: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct KnowledgeArticle {
    pub id: u64,
    pub language: String,
    pub category: String,
    pub title: String,
    pub body: String,
    pub sort: i32,
    pub show: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct Product {
    pub id: u64,
    pub name: String,
    pub category: String,
    pub description: String,
    pub icon: Option<String>,
    pub price: i64,
    pub delivery_mode: String,
    pub fields_json: String,
    #[serde(skip)]
    pub unlimited_sealed: Option<String>,
    /// How many of it one customer may buy; nothing is no limit.
    pub per_user_limit: Option<i64>,
    /// From how many units on the store says how few are left.
    pub low_stock: i32,
    pub show: bool,
    pub sort: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct ProductItem {
    pub id: u64,
    pub product_id: u64,
    #[serde(skip)]
    pub sealed_data: String,
    pub status: i32,
    pub order_id: Option<i64>,
    pub reserved_at: Option<i64>,
    pub sold_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct ProductDelivery {
    pub id: u64,
    pub order_id: i64,
    pub user_id: u64,
    pub product_id: u64,
    pub item_id: Option<i64>,
    #[serde(skip)]
    pub sealed_data: Option<String>,
    /// From the administrator to the buyer.
    pub note: Option<String>,
    pub status: i32,
    pub delivered_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct AppCatalogItem {
    pub id: u64,
    pub slug: String,
    pub category: String,
    pub category_title: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub download_url: String,
    pub urls_json: String,
    pub version: String,
    pub size: String,
    pub platforms_json: String,
    pub external: bool,
    pub show: bool,
    pub sort: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct AppBanner {
    pub id: u64,
    pub title: String,
    pub image_url: String,
    pub link_url: Option<String>,
    pub show: bool,
    pub sort: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct MusicSection {
    pub id: u64,
    pub name: String,
    pub icon: String,
    pub image: Option<String>,
    pub color: Option<String>,
    pub show: bool,
    pub sort: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct MusicTrack {
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub hash: String,
    pub format: String,
    /// In bytes; 0 for a stream nobody has looked at.
    pub size: i64,
    /// In milliseconds.
    pub duration: i32,
    /// In kbit/s.
    pub bitrate: i32,
    pub cover: Option<String>,
    pub color: Option<String>,
    pub lyrics: Option<String>,
    pub stream_url: Option<String>,
    pub show: bool,
    pub play_count: i64,
    pub like_count: i64,
    pub download_count: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct MusicSectionTrack {
    pub id: u64,
    pub section_id: u64,
    pub track_id: u64,
    pub sort: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct MusicDownload {
    pub id: u64,
    pub user_id: u64,
    pub track_id: u64,
    /// The day in Tehran, as 20261231.
    pub day: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct MusicLike {
    pub id: u64,
    pub user_id: u64,
    pub track_id: u64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct MusicUpload {
    pub id: u64,
    pub upload_id: String,
    pub user_id: u64,
    pub filename: String,
    pub format: String,
    pub total_size: i64,
    pub received_size: i64,
    pub status: String,
    pub temp_path: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct AgentSource {
    pub id: u64,
    pub kind: String,
    pub name: String,
    pub address: String,
    pub wanted: String,
    pub enabled: bool,
    pub auto: bool,
    pub every: i32,
    pub per_day: i32,
    pub options_json: String,
    pub last_run_at: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct AgentItem {
    pub id: u64,
    pub source_id: u64,
    pub kind: String,
    pub url: String,
    pub name: String,
    pub artist_or_pkg: String,
    pub version: String,
    pub state: String,
    pub score: i32,
    pub note: String,
    pub meta_json: String,
    pub published_ref: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
