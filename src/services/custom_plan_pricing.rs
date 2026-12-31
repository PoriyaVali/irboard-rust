//! What a tailored package costs: a curve through the prices an admin has approved for it.
//!
//! PHP Irboard's `CustomPlanSettingsService`. The admin marks the plans that sell one fixed amount
//! of traffic and approves some of their periods as references. The prices themselves stay where
//! plans are edited. A reference that stops being fit takes packages off sale until somebody has
//! looked at it: they are never sold at a price nobody has seen.

use crate::models::{Plan, PlanExtra};
use crate::services::{commerce, exchange, refusal, settings};
use laravel::db;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, ops::RangeInclusive};
use uuid::Uuid;

/// The setting, in the form PHP Irboard keeps it in.
const KEY: &str = "custom_plan_pricing";
pub const VOLUMES: RangeInclusive<i64> = 1..=1024;
pub const DAYS: RangeInclusive<i64> = 1..=365;

const OFFSET_GB: i64 = 150;
const REFERENCE_GB: i64 = 185;
const REFERENCE_DAYS: i64 = 30;
const ALPHA: f64 = 1.13;
const BETA: f64 = 0.20;
/// The traffic of a plan with this reset method is for its whole time.
const NEVER_RESET: i32 = 2;

/// Why a price cannot be a reference, and what the admin reads about it.
pub const REASONS: [(&str, &str); 14] = [
    ("not_finite_total", "تأیید صریح حجم کل محدود لازم است"),
    ("hidden_plan", "تعرفه مخفی است"),
    ("capacity_limited", "تعرفه محدودیت ظرفیت فروش دارد"),
    ("invalid_volume", "حجم باید بین ۱ تا ۱۰۲۴ گیگ باشد"),
    ("resetting_quota", "حجم تعرفه در طول دوره دوباره شارژ می‌شود"),
    ("invalid_access", "تنظیمات گروه، دستگاه یا سرعت معتبر نیست"),
    ("exchange_unavailable", "نرخ تبدیل موجود نیست"),
    ("missing_price", "قیمت مثبت قابل فروش وجود ندارد"),
    ("invalid_usd_price", "قیمت دلاری اصلی معتبر نیست"),
    ("plan_missing", "تعرفه انتخاب‌شده حذف شده است"),
    (
        "mixed_cohort",
        "گروه دسترسی، تعداد دستگاه و سرعت همه مراجع باید یکسان باشد",
    ),
    ("no_references", "حداقل یک تعرفه و دوره معتبر انتخاب کنید"),
    ("invalid_configuration", "تنظیمات ذخیره‌شده خوانا نیست"),
    ("schema_unavailable", "زیرساخت پایگاه داده آماده نیست"),
];

/// The periods a price can be a reference for, by the name of their price.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Period {
    #[serde(rename = "month_price")]
    Month,
    #[serde(rename = "quarter_price")]
    Quarter,
    #[serde(rename = "half_year_price")]
    HalfYear,
    #[serde(rename = "year_price")]
    Year,
}

impl Period {
    const ALL: [Self; 4] = [Self::Month, Self::Quarter, Self::HalfYear, Self::Year];

    fn key(self) -> &'static str {
        match self {
            Self::Month => "month_price",
            Self::Quarter => "quarter_price",
            Self::HalfYear => "half_year_price",
            Self::Year => "year_price",
        }
    }

    fn days(self) -> i64 {
        match self {
            Self::Month => 30,
            Self::Quarter => 90,
            Self::HalfYear => 180,
            Self::Year => 365,
        }
    }
}

/// What the traffic of a plan is. Only an admin knows: a "500 GB" plan may be a fair use limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Quota {
    Unknown,
    FiniteTotal,
    UnlimitedFup,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Classification {
    plan_id: u64,
    quota_type: Quota,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    plan_id: u64,
    period: Period,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Configuration {
    enabled: bool,
    classifications: Vec<Classification>,
    references: Vec<Reference>,
}

impl Configuration {
    /// Nothing is guessed about a form that is not exactly as it should be.
    fn read(form: &Value) -> Option<Self> {
        let mut read = Self::deserialize(form).ok()?;
        read.classifications.sort_by_key(|row| row.plan_id);
        read.references.sort_by_key(|row| (row.plan_id, row.period.key()));
        let ids = read.classifications.iter().map(|row| row.plan_id);
        let fit = read.classifications.len() <= 300
            && read.references.len() <= 1000
            && ids
                .chain(read.references.iter().map(|row| row.plan_id))
                .all(|id| id > 0)
            && read
                .classifications
                .windows(2)
                .all(|pair| pair[0].plan_id != pair[1].plan_id)
            && read.references.windows(2).all(|pair| pair[0] != pair[1])
            && json!(read).to_string().len() <= 60_000;
        fit.then_some(read)
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u8,
    /// New with every save: a quote made before it is not good after it.
    generation: String,
    configuration: Value,
}

/// The setting as it stands.
struct Saved {
    /// `None` when what is stored cannot be read.
    configuration: Option<Configuration>,
    revision: String,
}

impl Saved {
    async fn load() -> laravel::Result<Self> {
        let raw = settings::get(KEY).await?;
        Ok(Self {
            configuration: match &raw {
                None => Some(Configuration::default()),
                Some(raw) => serde_json::from_str::<Stored>(raw)
                    .ok()
                    .filter(|stored| stored.version == 1)
                    .and_then(|stored| Configuration::read(&stored.configuration)),
            },
            revision: digest(&raw),
        })
    }
}

fn digest(of: &impl Serialize) -> String {
    let text = serde_json::to_string(of).unwrap_or_default();
    Sha256::digest(text).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a plan lets its customers use. All references have the same, and so has what is sold.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Access {
    pub group_id: i64,
    pub device_limit: Option<i32>,
    pub speed_limit: Option<i32>,
    pub reset_traffic_method: i32,
}

/// The price of a plan for one period.
#[derive(Clone, Serialize)]
struct Offer {
    period: Period,
    duration_days: i64,
    price_usd: Option<f64>,
    price_toman: Option<i64>,
    price_source: &'static str,
    eligible: bool,
    reasons: Vec<&'static str>,
}

#[derive(Clone, Serialize)]
struct Candidate {
    plan_id: u64,
    plan_name: String,
    volume_gb: i64,
    cohort: Access,
    periods: Vec<Offer>,
    quota_type: Quota,
}

/// Every ordinary plan with its prices as they are now.
struct Sources {
    candidates: Vec<Candidate>,
    rate: i64,
    revision: String,
}

impl Sources {
    async fn load() -> laravel::Result<Self> {
        let rate = exchange::current().await?;
        let default_reset = settings::get_i64("reset_traffic_method", 0).await? as i32;
        let extras: HashMap<u64, PlanExtra> = PlanExtra::query()
            .get()
            .await?
            .into_iter()
            .map(|extra| (extra.plan_id, extra))
            .collect();
        let candidates: Vec<Candidate> = Plan::query()
            .order_by(Plan::id.asc())
            .get()
            .await?
            .iter()
            .filter_map(|plan| {
                let extra = extras.get(&plan.id);
                if extra.is_some_and(|extra| extra.custom_key.is_some()) {
                    return None;
                }
                Some(candidate(plan, extra, rate, default_reset))
            })
            .collect();
        Ok(Self {
            revision: digest(&(&candidates, rate)),
            candidates,
            rate,
        })
    }
}

fn candidate(plan: &Plan, extra: Option<&PlanExtra>, rate: i64, default_reset: i32) -> Candidate {
    let cohort = Access {
        group_id: extra.and_then(|extra| extra.group_id).unwrap_or(0),
        device_limit: extra.and_then(|extra| extra.device_limit),
        speed_limit: extra.and_then(|extra| extra.speed_limit),
        reset_traffic_method: extra
            .and_then(|extra| extra.reset_traffic_method)
            .unwrap_or(default_reset),
    };
    let negative = |limit: Option<i32>| limit.is_some_and(|limit| limit < 0);
    let unfit = [
        (!plan.enabled || extra.is_some_and(|extra| !extra.show), "hidden_plan"),
        (
            extra.is_some_and(|extra| extra.capacity_limit.is_some()),
            "capacity_limited",
        ),
        (!VOLUMES.contains(&plan.quota_gib), "invalid_volume"),
        (cohort.reset_traffic_method != NEVER_RESET, "resetting_quota"),
        (
            cohort.group_id <= 0 || negative(cohort.device_limit) || negative(cohort.speed_limit),
            "invalid_access",
        ),
        (rate <= 0, "exchange_unavailable"),
    ];
    let usd_prices = extra.map(exchange::usd_prices).unwrap_or_default();
    let periods = Period::ALL
        .into_iter()
        .map(|period| {
            let toman = commerce::plan_period_price(plan, extra, period.key());
            let own = usd_prices.get(period.key()).copied();
            let usd = own.or_else(|| toman.filter(|_| rate > 0).map(|toman| toman as f64 / rate as f64));
            let mut reasons: Vec<&str> = unfit.iter().filter(|(bad, _)| *bad).map(|(_, why)| *why).collect();
            if toman.is_none_or(|toman| toman <= 0) {
                reasons.push("missing_price");
            }
            if usd.is_none_or(|usd| !usd.is_finite() || usd <= 0.0) {
                reasons.push("invalid_usd_price");
            }
            Offer {
                period,
                duration_days: period.days(),
                price_usd: usd.filter(|usd| usd.is_finite()),
                price_toman: toman,
                price_source: if own.is_some() { "usd" } else { "toman" },
                eligible: reasons.is_empty(),
                reasons,
            }
        })
        .collect();
    Candidate {
        plan_id: plan.id,
        plan_name: plan.name.clone(),
        volume_gb: plan.quota_gib,
        cohort,
        periods,
        quota_type: Quota::Unknown,
    }
}

fn factor(volume_gb: i64, days: i64) -> f64 {
    ((volume_gb + OFFSET_GB) as f64 / REFERENCE_GB as f64).powf(ALPHA)
        * (days as f64 / REFERENCE_DAYS as f64).powf(BETA)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    base_usd: f64,
    offset_gb: i64,
    reference_gb: i64,
    reference_days: i64,
    alpha: f64,
    beta: f64,
}

impl Model {
    /// The curve that has as many references above it as below.
    fn through(points: &[Point]) -> Self {
        let mut bases: Vec<f64> = points
            .iter()
            .map(|point| point.price_usd / factor(point.volume_gb, point.duration_days))
            .collect();
        bases.sort_by(f64::total_cmp);
        let middle = bases.len() / 2;
        let base_usd = if bases.len() % 2 == 1 {
            bases[middle]
        } else {
            f64::midpoint(bases[middle - 1], bases[middle])
        };
        Self {
            base_usd,
            offset_gb: OFFSET_GB,
            reference_gb: REFERENCE_GB,
            reference_days: REFERENCE_DAYS,
            alpha: ALPHA,
            beta: BETA,
        }
    }

    pub fn price_usd(&self, volume_gb: i64, days: i64) -> f64 {
        self.base_usd * factor(volume_gb, days)
    }
}

/// A price the curve is drawn through.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Point {
    plan_id: u64,
    plan_name: String,
    volume_gb: i64,
    duration_days: i64,
    period: Period,
    price_usd: f64,
    price_source: &'static str,
}

/// What packages cost now, and what comes with them.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pricing {
    enabled: bool,
    pub model: Model,
    bounds: Value,
    currency: &'static str,
    pub exchange_rate: i64,
    pub pricing_revision: String,
    pub source_plan_id: u64,
    pub cohort: Access,
    source_points: Vec<Point>,
}

struct Evaluation {
    candidates: Vec<Candidate>,
    errors: Vec<Value>,
    pricing: Option<Pricing>,
}

fn evaluate(configuration: &Configuration, sources: &Sources, settings_revision: &str) -> Evaluation {
    let mut candidates = sources.candidates.clone();
    for candidate in &mut candidates {
        candidate.quota_type = configuration
            .classifications
            .iter()
            .find(|row| row.plan_id == candidate.plan_id)
            .map_or(Quota::Unknown, |row| row.quota_type);
        if candidate.quota_type != Quota::FiniteTotal {
            for offer in &mut candidate.periods {
                offer.reasons.push("not_finite_total");
                offer.eligible = false;
            }
        }
    }
    let mut errors = Vec::new();
    let mut points: Vec<Point> = Vec::new();
    let mut cohort: Option<&Access> = None;
    for reference in &configuration.references {
        let mut refuse = |why: &str| {
            errors.push(json!({ "code": why, "plan_id": reference.plan_id, "period": reference.period }));
        };
        let found = candidates
            .iter()
            .find(|candidate| candidate.plan_id == reference.plan_id)
            .and_then(|candidate| {
                let offer = candidate
                    .periods
                    .iter()
                    .find(|offer| offer.period == reference.period)?;
                Some((candidate, offer))
            });
        let Some((candidate, offer)) = found else {
            refuse("plan_missing");
            continue;
        };
        offer.reasons.iter().for_each(|why| refuse(why));
        let Some(price_usd) = offer.price_usd.filter(|_| offer.eligible) else {
            continue;
        };
        if cohort.is_some_and(|cohort| *cohort != candidate.cohort) {
            refuse("mixed_cohort");
            continue;
        }
        cohort = Some(&candidate.cohort);
        points.push(Point {
            plan_id: candidate.plan_id,
            plan_name: candidate.plan_name.clone(),
            volume_gb: candidate.volume_gb,
            duration_days: offer.duration_days,
            period: offer.period,
            price_usd,
            price_source: offer.price_source,
        });
    }
    if configuration.enabled && configuration.references.is_empty() {
        errors.push(json!({ "code": "no_references" }));
    }
    let pricing = cohort.filter(|_| errors.is_empty()).map(|cohort| {
        let model = Model::through(&points);
        Pricing {
            enabled: true,
            bounds: json!({
                "volume_gb": { "min": VOLUMES.start(), "max": VOLUMES.end() },
                "duration_days": { "min": DAYS.start(), "max": DAYS.end() },
            }),
            currency: "Toman",
            exchange_rate: sources.rate,
            pricing_revision: digest(&(&model, &points, cohort, sources.rate, settings_revision)),
            source_plan_id: points[0].plan_id,
            cohort: cohort.clone(),
            model,
            source_points: points,
        }
    });
    Evaluation {
        candidates,
        errors,
        pricing,
    }
}

/// The admin's page: `draft` in place of what is saved, or the saved form itself.
fn view(saved: &Saved, sources: &Sources, draft: Option<&Configuration>) -> Value {
    let default = Configuration::default();
    let configuration = draft.or(saved.configuration.as_ref()).unwrap_or(&default);
    let mut evaluation = evaluate(configuration, sources, &saved.revision);
    if draft.is_none() && saved.configuration.is_none() {
        evaluation.errors = vec![json!({ "code": "invalid_configuration" })];
        evaluation.pricing = None;
    }
    json!({
        "capable": true,
        "settings_revision": saved.revision,
        "source_revision": sources.revision,
        "configuration": configuration,
        "formula": "P(d,t) = A * ((d + 150) / 185)^1.13 * (t / 30)^0.20",
        "rounding": "floor_toman_1000",
        "candidates": evaluation.candidates,
        "validation": { "valid": evaluation.errors.is_empty(), "errors": evaluation.errors },
        "preview": evaluation.pricing.map_or_else(|| json!({ "enabled": false }), |pricing| json!(pricing)),
    })
}

pub async fn fetch() -> laravel::Result<Value> {
    Ok(view(&Saved::load().await?, &Sources::load().await?, None))
}

/// The admin's form, with the revisions of the page it was filled in on.
pub struct Draft<'a> {
    pub configuration: &'a Value,
    pub settings_revision: &'a str,
    pub source_revision: &'a str,
}

impl Draft<'_> {
    fn read(&self) -> laravel::Result<Configuration> {
        Configuration::read(self.configuration)
            .ok_or_else(|| refusal::refuse(422, "custom_settings_invalid", "فرم تنظیمات بستهٔ دست‌دوز معتبر نیست."))
    }

    fn check(&self, saved: &Saved, sources: &Sources) -> laravel::Result<()> {
        if self.settings_revision == saved.revision && self.source_revision == sources.revision {
            return Ok(());
        }
        Err(refusal::refuse(
            409,
            "custom_settings_stale",
            "تنظیمات یا قیمت تعرفه‌ها در جای دیگری تغییر کرده است؛ صفحه را دوباره بارگذاری کنید.",
        ))
    }
}

/// What a form would do, without saving it.
pub async fn preview(draft: Draft<'_>) -> laravel::Result<Value> {
    let (saved, sources) = (Saved::load().await?, Sources::load().await?);
    draft.check(&saved, &sources)?;
    Ok(view(&saved, &sources, Some(&draft.read()?)))
}

pub async fn save(draft: Draft<'_>) -> laravel::Result<Value> {
    let configuration = draft.read()?;
    db::transaction(async |_| {
        let (saved, sources) = (Saved::load().await?, Sources::load().await?);
        draft.check(&saved, &sources)?;
        let shown = view(&saved, &sources, Some(&configuration));
        let errors = &shown["validation"]["errors"];
        if let Some(first) = errors[0]["code"].as_str() {
            let why = REASONS
                .iter()
                .find(|(code, _)| *code == first)
                .map_or(first, |(_, why)| *why);
            return Err(refusal::refuse_with(
                422,
                "custom_settings_invalid",
                format!("مراجع انتخاب‌شده معتبر نیستند: {why}."),
                Map::from_iter([
                    ("errors".to_owned(), errors.clone()),
                    ("data".to_owned(), shown.clone()),
                ]),
            ));
        }
        let stored = Stored {
            version: 1,
            generation: Uuid::new_v4().to_string(),
            configuration: json!(configuration),
        };
        settings::set(KEY, json!(stored).to_string()).await?;
        Ok(view(&Saved::load().await?, &sources, None))
    })
    .await
}

/// What packages cost, while they are on sale.
pub async fn on_sale() -> laravel::Result<Option<Pricing>> {
    let saved = Saved::load().await?;
    let Some(configuration) = saved.configuration.filter(|configuration| configuration.enabled) else {
        return Ok(None);
    };
    Ok(evaluate(&configuration, &Sources::load().await?, &saved.revision).pricing)
}
