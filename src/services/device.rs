use crate::models::{DeviceBan, User, UserNetwork, UserProfile};
use laravel::{
    cache, db,
    model::{create, update},
    time::ToSpan,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const MAX_HEADER: usize = 512;
const MAX_PAIRS: usize = 4;
const MAX_IDS_PER_DEVICE: usize = 8;
const MAX_DEVICES: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceRecord {
    pub ids: Vec<String>,
    pub f: i64,
    pub l: i64,
    pub n: i64,
}

pub fn parse_header(header: &str) -> Vec<String> {
    if header.is_empty() || header.len() > MAX_HEADER {
        return Vec::new();
    }
    let mut set = BTreeSet::new();
    for part in header.split(',') {
        let pair = part.trim().to_ascii_lowercase();
        if let Some((kind, hash)) = pair.split_once(':')
            && (2..=16).contains(&kind.len())
            && kind.bytes().all(|b| b.is_ascii_lowercase())
            && hash.len() == 64
            && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            set.insert(pair);
            if set.len() >= MAX_PAIRS {
                break;
            }
        }
    }
    set.into_iter().collect()
}

pub fn merge_devices(devices: Vec<DeviceRecord>, ids: Vec<String>, now: i64) -> Vec<DeviceRecord> {
    let mut merged = DeviceRecord {
        ids: ids.clone(),
        f: now,
        l: now,
        n: 1,
    };
    let mut rest = Vec::new();
    let incoming_set: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    for dev in devices {
        if dev.ids.iter().any(|h| incoming_set.contains(h.as_str())) {
            merged.f = merged.f.min(dev.f);
            merged.l = merged.l.max(dev.l);
            merged.n += dev.n;
            for old_id in dev.ids {
                if !merged.ids.contains(&old_id) && merged.ids.len() < MAX_IDS_PER_DEVICE {
                    merged.ids.push(old_id);
                }
            }
        } else {
            rest.push(dev);
        }
    }
    rest.push(merged);
    if rest.len() > MAX_DEVICES {
        rest.sort_by(|a, b| b.n.cmp(&a.n).then_with(|| b.l.cmp(&a.l)));
        rest.truncate(MAX_DEVICES);
    }
    rest
}

pub async fn record_from_header(user_id: u64, header: Option<&str>) {
    let Some(raw) = header else {
        return;
    };
    let ids = parse_header(raw);
    if ids.is_empty() {
        return;
    }
    let gate = format!(
        "device_ids_seen_{user_id}_{}",
        crate::services::access::hash(&ids.join(","))
    );
    if cache::get::<i32>(&gate).await.ok().flatten().is_some() {
        return;
    }
    let _ = cache::put(&gate, &1_i32, 6.hours()).await;
    if let Ok(mut profile) = crate::services::auth_api::ensure_profile(user_id).await {
        let existing: Vec<DeviceRecord> = serde_json::from_str(&profile.device_ids).unwrap_or_default();
        let now = laravel::now().timestamp().as_second();
        let updated = merge_devices(existing, ids, now);
        let count = updated.len() as i32;
        if let Ok(serialized) = serde_json::to_string(&updated) {
            let _ = update!(profile {
                device_ids: &serialized,
                device_count: count,
            })
            .await;
        }
    }
}

pub async fn is_device_banned(header: Option<&str>) -> bool {
    let Some(raw) = header else {
        return false;
    };
    let pairs = parse_header(raw);
    if pairs.is_empty() {
        return false;
    }
    let mut candidates = BTreeSet::new();
    for pair in &pairs {
        candidates.insert(pair.clone());
        if let Some((_, hash)) = pair.split_once(':') {
            candidates.insert(hash.to_owned());
        }
    }
    let Ok(bans) = DeviceBan::query().filter(DeviceBan::reverted_at.is_null()).get().await else {
        return false;
    };
    bans.iter().any(|b| candidates.contains(&b.hash))
}

pub async fn record_network(user_id: u64, x_network: Option<&str>, x_device_ids: Option<&str>) {
    let Some(raw) = x_network.map(str::trim).filter(|s| !s.is_empty() && s.len() <= 512) else {
        return;
    };
    let mut transport = String::new();
    let mut operator = String::new();
    let mut mnc = String::new();
    let mut asn = String::new();
    let mut network_name = String::new();
    for segment in raw.split(';') {
        if let Some((k, v)) = segment.split_once('=') {
            let val = v.trim().chars().take(64).collect::<String>();
            match k.trim() {
                "t" => transport = val,
                "op" => operator = val.to_ascii_lowercase(),
                "mnc" => mnc = val,
                "as" => asn = val,
                "nm" => network_name = val,
                _ => {}
            }
        }
    }
    if transport.is_empty() && operator.is_empty() && asn.is_empty() {
        return;
    }
    let device_hash = x_device_ids
        .map(parse_header)
        .and_then(|mut ids| ids.pop())
        .unwrap_or_else(|| "default".to_owned());
    let now = laravel::now().timestamp().as_second();
    if let Ok(existing) = UserNetwork::query()
        .filter(UserNetwork::user_id.eq(user_id) & UserNetwork::device_hash.eq(&device_hash))
        .first()
        .await
    {
        if let Some(mut row) = existing {
            let _ = update!(row {
                transport: &transport,
                operator: &operator,
                mnc: &mnc,
                asn: &asn,
                network_name: &network_name,
                seen_at: now,
            })
            .await;
        } else {
            let _ = create!(UserNetwork {
                user_id,
                device_hash: &device_hash,
                transport: &transport,
                operator: &operator,
                mnc: &mnc,
                asn: &asn,
                network_name: &network_name,
                seen_at: now,
            })
            .await;
        }
    }
}

pub async fn shared_devices() -> laravel::Result<Vec<Value>> {
    let profiles = UserProfile::query()
        .filter(UserProfile::device_count.gt(0))
        .get()
        .await?;
    let mut users_map = BTreeMap::new();
    for u in User::query().get().await? {
        users_map.insert(u.id, u.email);
    }
    let mut hash_users: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for p in &profiles {
        let records: Vec<DeviceRecord> = serde_json::from_str(&p.device_ids).unwrap_or_default();
        for rec in records {
            for id in rec.ids {
                hash_users.entry(id).or_default().push(json!({
                    "user_id": p.user_id,
                    "email": users_map.get(&p.user_id).cloned().unwrap_or_default(),
                    "banned": p.banned,
                    "sightings": rec.n,
                    "last_seen": rec.l,
                }));
            }
        }
    }
    let mut out: Vec<Value> = hash_users
        .into_iter()
        .filter(|(_, accounts)| accounts.len() > 1)
        .map(|(hash, accounts)| {
            json!({
                "hash": hash,
                "account_count": accounts.len(),
                "accounts": accounts,
            })
        })
        .collect();
    out.sort_by(|a, b| b["account_count"].as_u64().cmp(&a["account_count"].as_u64()));
    Ok(out)
}

pub async fn lookup_hash(hash: &str) -> laravel::Result<Vec<Value>> {
    let needle = hash.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let profiles = UserProfile::query()
        .filter(UserProfile::device_count.gt(0))
        .get()
        .await?;
    let mut results = Vec::new();
    for p in profiles {
        let records: Vec<DeviceRecord> = serde_json::from_str(&p.device_ids).unwrap_or_default();
        if records.iter().any(|r| r.ids.iter().any(|id| id.contains(&needle)))
            && let Some(user) = User::find(p.user_id).await?
        {
            results.push(json!({
                "user_id": user.id,
                "email": user.email,
                "banned": p.banned,
                "device_count": p.device_count,
                "devices": records,
            }));
        }
    }
    Ok(results)
}

pub async fn ban_device(admin_id: u64, hash: &str, user_ids: &[u64], reason: &str) -> laravel::Result<DeviceBan> {
    let clean_hash = hash.trim().to_ascii_lowercase();
    laravel::abort_if(clean_hash.is_empty(), 422)?;
    let batch_id = Uuid::new_v4().to_string();
    let ban = db::transaction(async |_| {
        let mut prior_banned = Vec::new();
        let mut newly_banned = Vec::new();
        for &uid in user_ids {
            let mut profile = crate::services::auth_api::ensure_profile(uid).await?;
            if profile.banned {
                prior_banned.push(uid);
            } else {
                update!(profile { banned: true }).await?;
                crate::services::auth_api::revoke_all_sessions(uid).await?;
            }
            newly_banned.push(uid);
        }
        let ban = create!(DeviceBan {
            hash: &clean_hash,
            batch_id: &batch_id,
            reason: reason.trim(),
            banned_user_ids: &serde_json::to_string(&newly_banned).unwrap_or_else(|_| "[]".into()),
            prior_banned_ids: &serde_json::to_string(&prior_banned).unwrap_or_else(|_| "[]".into()),
            admin_user_id: admin_id as i64,
            reverted_at: None::<i64>,
        })
        .await?;
        Ok(ban)
    })
    .await?;
    tracing::warn!(target: "irboard::security", admin_id, device_hash = %ban.hash, count = user_ids.len(), "device banned");
    Ok(ban)
}

pub async fn revert_ban(ban_id: u64) -> laravel::Result<()> {
    db::transaction(async |_| {
        let mut ban = DeviceBan::find_or_fail(ban_id).await?;
        if ban.reverted_at.is_some() {
            return Ok(());
        }
        let banned_ids: Vec<u64> = serde_json::from_str(&ban.banned_user_ids).unwrap_or_default();
        let prior_ids: BTreeSet<u64> = serde_json::from_str::<Vec<u64>>(&ban.prior_banned_ids)
            .unwrap_or_default()
            .into_iter()
            .collect();
        for uid in banned_ids {
            if !prior_ids.contains(&uid)
                && let Some(mut p) = UserProfile::first_where(UserProfile::user_id.eq(uid)).await?
            {
                update!(p { banned: false }).await?;
            }
        }
        let now = laravel::now().timestamp().as_second();
        update!(ban { reverted_at: Some(now) }).await?;
        Ok(())
    })
    .await?;
    tracing::info!(target: "irboard::security", ban_id, "device ban reverted");
    Ok(())
}

pub async fn forget_device(user_id: u64, hash: &str) -> laravel::Result<()> {
    let needle = hash.trim().to_ascii_lowercase();
    if let Some(mut profile) = UserProfile::first_where(UserProfile::user_id.eq(user_id)).await? {
        let records: Vec<DeviceRecord> = serde_json::from_str(&profile.device_ids).unwrap_or_default();
        let filtered: Vec<DeviceRecord> = records
            .into_iter()
            .filter(|r| {
                !r.ids
                    .iter()
                    .any(|id| id == &needle || id.ends_with(&format!(":{needle}")))
            })
            .collect();
        let count = filtered.len() as i32;
        let serialized = serde_json::to_string(&filtered).unwrap_or_else(|_| "[]".into());
        update!(profile {
            device_ids: &serialized,
            device_count: count,
        })
        .await?;
    }
    Ok(())
}
