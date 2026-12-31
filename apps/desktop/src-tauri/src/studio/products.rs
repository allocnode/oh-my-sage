//! Public products and published specifications. This index has no household
//! identifiers, room names, credentials, rules, or inferred card permissions.
use super::{ASSET_ERROR, cache_root, fetch_limited, product_url, store_file};
use crate::Reply;
use mijia_service::directory::device_kind as kind;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, LazyLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Mutex, OnceCell, RwLock};

const SOURCE: &str = "https://home.mi.com/cgi-op/api/v1/baike";
const RELEASES: &str = "https://miot-spec.org/miot-spec-v2/instances?status=released";
const TYPES: &str = "https://miot-spec.org/miot-spec-v2/template/list/device";
const MAKERS: &str = "https://cdn.cnbj1.fds.api.mi-img.com/res-conf/xiaomi-home/manufacturer.json";
const DAY: u64 = 86400;
const DB: &str = "model-catalog-v1.json";
static INDEX: OnceCell<RwLock<Arc<Book>>> = OnceCell::const_new();
// Only models from an actual directory or the public release list are
// candidates for an individual catalogue query. Local drafts may contain aliases.
static OBSERVED: LazyLock<std::sync::RwLock<BTreeSet<String>>> = LazyLock::new(Default::default);
pub(crate) fn observe<'a>(rows: impl Iterator<Item = &'a Value>) {
    if let Ok(mut models) = OBSERVED.write() {
        for key in rows
            .filter_map(|item| item["model"].as_str())
            .filter(|k| model_key(k))
        {
            if !models.contains(key) {
                models.insert(key.to_owned());
            }
        }
    }
}
static SYNC: Mutex<()> = Mutex::const_new(());
static RETRY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Product {
    name: String,
    brand: String,
    group: String,
    pd_id: u64,
    pt_id: u64,
    real_icon: String,
    update_time: u64,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct MobileProduct {
    name: String,
    icon: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct TypeNames {
    en: String,
    zh_cn: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    mobile: BTreeMap<String, MobileProduct>,
    catalog_at: u64,
    latest_at: u64,
    specs_at: u64,
    types_at: u64,
    types: BTreeMap<String, TypeNames>,
    makers_at: u64,
    products: BTreeMap<String, Product>,
    // Preserve all versions. A product type is only a display hint.
    releases: BTreeMap<String, Vec<String>>,
    makers: BTreeMap<String, String>,
    misses: BTreeMap<String, u64>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn due(ts: u64, time: u64, interval: u64) -> bool {
    ts == 0 || ts > time || time - ts >= interval
}

pub(crate) fn model_key(key: &str) -> bool {
    key.len() <= 96
        && key.contains('.')
        && key.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
}

fn update_product(index: &mut BTreeMap<String, Product>, row: &Value, group: &str) -> bool {
    let Some(key) = row["model"].as_str().filter(|s| model_key(s)) else {
        return false;
    };
    let Ok(mut product) = Product::deserialize(row) else {
        return false;
    };
    if product.name.trim().is_empty() || product.pd_id == 0 {
        return false;
    }
    product.group = group.to_string();
    if let Some(old) = index.get(key) {
        if product.update_time < old.update_time {
            return true;
        }
        if product.group.is_empty() {
            product.group.clone_from(&old.group);
        }
        if old.pd_id == product.pd_id && product.real_icon.is_empty() {
            product.real_icon.clone_from(&old.real_icon);
        }
    }
    index.insert(key.to_string(), product);
    true
}

fn published(raw: &Value) -> Option<BTreeMap<String, Vec<String>>> {
    let mut out = BTreeMap::<String, Vec<String>>::new();
    for row in raw["instances"].as_array()? {
        let Some(key) = row["model"].as_str().filter(|s| model_key(s)) else {
            continue;
        };
        let Some(urn) = row["type"]
            .as_str()
            .filter(|s| super::model(s) && kind(s).is_some())
        else {
            continue;
        };
        let defs = out.entry(key.into()).or_default();
        if !defs.iter().any(|def| def == urn) {
            defs.push(urn.to_owned())
        }
    }
    (!out.is_empty()).then_some(out)
}

impl Book {
    fn portraits(&self, model: &str) -> Vec<String> {
        let mut keys = Vec::with_capacity(2);
        for src in [
            self.mobile.get(model).map(|p| &p.icon),
            self.products.get(model).map(|p| &p.real_icon),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(path) = product_url(src)
                && keys.last() != Some(&path)
            {
                keys.push(path)
            }
        }
        keys
    }
    fn profile(&self, model: &str) -> Option<Value> {
        let item = self.products.get(model);
        let versions = self.releases.get(model);
        let phone = self.mobile.get(model);
        let family = versions.and_then(|all| {
            let first = kind(all.first()?)?;
            all.iter()
                .all(|urn| kind(urn) == Some(first))
                .then_some(first)
        });
        let maker = model
            .split_once('.')
            .and_then(|(prefix, _)| self.makers.get(prefix));
        if item.is_none() && versions.is_none() && phone.is_none() && maker.is_none() {
            return None;
        }
        let portraits = self.portraits(model);
        let name = phone
            .map(|p| &p.name)
            .filter(|s| !s.is_empty())
            .or_else(|| item.map(|p| &p.name));
        Some(json!({
            "name": name, "brand": item.map(|p| &p.brand), "group": item.map(|p| &p.group),
            "productId": item.map(|p| p.pd_id), "subcategoryId": item.map(|p| p.pt_id),
            "manufacturer": maker, "type": family,
            "typeNames": family.and_then(|key| self.types.get(key)),
            "icon": portraits.first(), "fallbackIcon": portraits.get(1)
        }))
    }
    fn due(&self, time: u64) -> bool {
        due(self.catalog_at, time, 7 * DAY)
            || due(self.latest_at, time, DAY)
            || due(self.specs_at, time, DAY)
            || due(self.types_at, time, 7 * DAY)
            || due(self.makers_at, time, 14 * DAY)
    }
    fn missing(&self, key: &str, time: u64) -> bool {
        self.mobile.get(key).is_none_or(|p| p.icon.is_empty())
            && self
                .products
                .get(key)
                .is_none_or(|p| p.real_icon.is_empty())
            && self.misses.get(key).is_none_or(|&ts| due(ts, time, DAY))
            && (self.releases.contains_key(key)
                || OBSERVED.read().is_ok_and(|models| models.contains(key)))
    }
}

async fn source(url: &str) -> Option<Value> {
    let bytes = tokio::time::timeout(Duration::from_secs(8), fetch_limited(url, 12 * 1024 * 1024))
        .await
        .ok()?
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn section(id: i64) -> Option<Vec<Value>> {
    let mut raw = source(&format!("{SOURCE}/products/byCategory?ptId={id}")).await?;
    if raw["code"] != 0 {
        return None;
    }
    match raw.get_mut("data")?.get_mut("list")?.take() {
        Value::Array(items) if !items.is_empty() => Some(items),
        _ => None,
    }
}

// A missing department cannot erase the previous catalogue. A complete
// inventory and the smaller "new products" feed have different schedules.
async fn sync_sections(book: &mut Book, time: u64) -> Option<()> {
    let raw = source(&format!("{SOURCE}/productCategories")).await?;
    if raw["code"] != 0 {
        return None;
    }
    let groups: BTreeMap<_, _> = raw["data"]["list"]
        .as_array()?
        .iter()
        .filter_map(|v| Some((v["ptId"].as_i64()?, v["name"].as_str()?)))
        .collect();
    if groups.is_empty() {
        return None;
    }
    let full = due(book.catalog_at, time, 7 * DAY);
    let mut complete = true;
    let mut latest = true;
    // Fetch at most two departments at a time. Fold each response immediately.
    let mut entries = groups.into_iter().filter(|(id, _)| full || *id < 0);
    let mut departments = 0;
    while let Some((a, name)) = entries.next() {
        let second = entries.next();
        let (left, right) = tokio::join!(section(a), async {
            if let Some((id, label)) = second {
                Some((id, label, section(id).await))
            } else {
                None
            }
        });
        for (id, group, rows) in [Some((a, name, left)), right].into_iter().flatten() {
            if id > 0 {
                departments += 1
            }
            match rows {
                Some(rows) => {
                    for row in rows {
                        update_product(&mut book.products, &row, if id > 0 { group } else { "" });
                    }
                }
                None if id > 0 => complete = false,
                None => latest = false,
            }
        }
    }
    if full && complete && departments > 0 {
        book.catalog_at = time
    }
    if latest {
        book.latest_at = time
    }
    Some(())
}

fn type_names(raw: &Value) -> BTreeMap<String, TypeNames> {
    raw["result"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let family = kind(row["type"].as_str()?)?;
            let description = TypeNames::deserialize(&row["description"]).ok()?;
            Some((family.to_string(), description))
        })
        .collect()
}

async fn sync(book: &mut Book, time: u64, root: Option<&Path>) {
    let (specs_at, types_at, makers_at) = (book.specs_at, book.types_at, book.makers_at);
    let metadata = async {
        let releases = if due(specs_at, time, DAY) {
            source(RELEASES).await.as_ref().and_then(published)
        } else {
            None
        };
        let names = if due(types_at, time, 7 * DAY) {
            let raw =
                tokio::time::timeout(Duration::from_secs(8), super::resource(root, TYPES, None))
                    .await
                    .ok()
                    .and_then(Result::ok);
            raw.and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .map(|table| type_names(&table))
        } else {
            None
        };
        let makers = if due(makers_at, time, 14 * DAY) {
            source(MAKERS).await
        } else {
            None
        };
        (releases, names, makers)
    };
    let categories = async {
        if due(book.catalog_at, time, 7 * DAY) || due(book.latest_at, time, DAY) {
            let _ = sync_sections(book, time).await;
        }
    };
    let ((releases, names, makers), ()) = tokio::join!(metadata, categories);
    if let Some(table) = releases {
        book.releases.extend(table);
        book.specs_at = time;
    }
    if let Some(labels) = names.filter(|v| !v.is_empty()) {
        book.types.extend(labels);
        book.types_at = time;
    }
    if let Some(raw) = makers.as_ref().and_then(Value::as_object) {
        let vendors: BTreeMap<_, _> = raw
            .iter()
            .filter_map(|(id, v)| Some((id.clone(), v["name"].as_str()?.to_owned())))
            .collect();
        if !vendors.is_empty() {
            book.makers.extend(vendors);
            book.makers_at = time
        }
    }
}

async fn index(root: Option<&Path>) -> &'static RwLock<Arc<Book>> {
    INDEX
        .get_or_init(|| async move {
            let book = root
                .and_then(|p| {
                    let path = p.join(DB);
                    let meta = path.symlink_metadata().ok()?;
                    if !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
                        return None;
                    }
                    serde_json::from_slice::<Book>(&std::fs::read(path).ok()?).ok()
                })
                .unwrap_or_default();
            RwLock::new(Arc::new(book))
        })
        .await
}

async fn update(root: Option<&Path>, keys: &[String]) -> Arc<Book> {
    use std::sync::atomic::Ordering::Relaxed;
    let state = index(root).await;
    let _guard = SYNC.lock().await;
    let previous = state.read().await.clone();
    let time = now();
    if RETRY.load(Relaxed) > time {
        return previous;
    }
    let refresh = previous.due(time);
    if !refresh && !keys.iter().any(|k| previous.missing(k, time)) {
        return previous;
    }
    let mut book = (*previous).clone();
    if refresh {
        let _ = tokio::time::timeout(Duration::from_secs(36), sync(&mut book, time, root)).await;
    }
    book.misses.retain(|_, ts| !due(*ts, time, DAY));
    let mut unavailable = false;
    let direct = async {
        for key in keys {
            // Virtual products can be absent from the department lists.
            if !book.missing(key, time) || !model_key(key) {
                continue;
            }
            let Some(raw) = source(&format!("{SOURCE}/product?model={key}")).await else {
                unavailable = true;
                break;
            };
            if raw["code"] == 0
                && raw["data"]["model"] == key.as_str()
                && update_product(&mut book.products, &raw["data"], "")
                && book
                    .products
                    .get(key)
                    .is_some_and(|p| !p.real_icon.is_empty())
            {
                book.misses.remove(key);
            } else if raw["code"] == 60008 || raw["code"] == 0 {
                book.misses.insert(key.clone(), time);
            } else {
                unavailable = true;
                break;
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(9), direct)
        .await
        .is_err()
        || unavailable
        || book.due(time)
    {
        RETRY.store(now() + 900, Relaxed);
    }
    // The phone view can finish fetching product photos during a refresh.
    let mut slot = state.write().await;
    if !Arc::ptr_eq(&previous, &slot) {
        book.mobile.clone_from(&slot.mobile);
    }
    persist(root, &book);
    *slot = Arc::new(book);
    slot.clone()
}

fn persist(root: Option<&Path>, book: &Book) {
    if let Some(dir) = root
        && let Ok(bytes) = serde_json::to_vec(book)
    {
        let _ = store_file(&dir.join(DB), &bytes);
    }
}

fn mobile_record(row: &Value) -> Option<MobileProduct> {
    let source = row["icon"].as_str()?.trim();
    let icon = if source.starts_with('/') && !source.starts_with("//") {
        format!("https://cdn.fds.api.xiaomi.com{source}")
    } else {
        source.to_owned()
    };
    product_url(&icon)?;
    Some(MobileProduct {
        name: row["name"].as_str().unwrap_or_default().to_owned(),
        icon,
    })
}

pub(crate) async fn absorb_mobile(app: &tauri::AppHandle, value: &mut Value) {
    ingest_mobile(cache_root(app).as_deref(), value).await
}

async fn ingest_mobile(root: Option<&Path>, value: &mut Value) {
    let products = value
        .as_object_mut()
        .and_then(|data| data.remove("products"));
    let Some(devices) = value["devices"].as_array() else {
        return;
    };
    observe(devices.iter());
    let Some(Value::Object(products)) = products else {
        return;
    };
    let mut slot = index(root).await.write().await;
    let mut changed = false;
    let mut profiles = serde_json::Map::new();
    for (key, row) in products {
        if !model_key(&key) || !devices.iter().any(|d| d["model"] == key.as_str()) {
            continue;
        }
        let Some(item) = mobile_record(&row) else {
            continue;
        };
        if slot.mobile.get(&key) != Some(&item) {
            Arc::make_mut(&mut *slot).mobile.insert(key.clone(), item);
            changed = true;
        }
        if let Some(profile) = slot.profile(&key) {
            profiles.insert(key, profile);
        }
    }
    if changed {
        persist(root, &slot);
    }
    value["profiles"] = Value::Object(profiles);
}

#[tauri::command]
pub async fn product_profiles(
    app: tauri::AppHandle,
    models: Vec<String>,
    refresh: bool,
) -> Reply<Value> {
    if models.len() > 1024 || !models.iter().all(|key| model_key(key)) {
        return Err(ASSET_ERROR);
    }
    let root = cache_root(&app);
    let book = if refresh {
        update(root.as_deref(), &models).await
    } else {
        index(root.as_deref()).await.read().await.clone()
    };
    let time = now();
    let stale = book.due(time) || models.iter().any(|k| book.missing(k, time));
    let rows: BTreeMap<_, _> = models
        .iter()
        .filter_map(|key| Some((key, book.profile(key)?)))
        .collect();
    Ok(json!({"profiles":rows,"stale":stale,"types":book.types,"typeRevision":book.types_at}))
}

pub(super) async fn image(model: &str, root: Option<&Path>) -> Reply<(&'static str, Vec<u8>)> {
    if !model_key(model) {
        return Err(ASSET_ERROR);
    }
    let mut book = index(root).await.read().await.clone();
    if book.portraits(model).is_empty() && (book.due(now()) || book.missing(model, now())) {
        book = update(root, &[model.to_string()]).await;
    }
    for path in book.portraits(model) {
        if let Some(key) = path.strip_prefix("./product/")
            && let Ok(image) = super::product(key, root).await
        {
            return Ok(image);
        }
    }
    Err(ASSET_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "demo.switch.wireless";
    const URN: &str = "urn:miot-spec-v2:device:remote-control:0000A021:sample:1";

    fn photo() -> Value {
        json!({"name":"Remote","model":KEY,"pdId":7,"ptId":45,"brand":"Lamp maker",
            "realIcon":"https://static.home.mi.com/test/controller.png","updateTime":8})
    }

    #[test]
    fn complete_new_and_partial_rows_coexist_by_exact_model() {
        let mut book = Book::default();
        let mut row = photo();
        assert!(update_product(&mut book.products, &row, "Switches"));
        row["name"] = json!("New name");
        row["updateTime"] = json!(9);
        row["realIcon"] = json!("");
        assert!(update_product(&mut book.products, &row, ""));
        assert!(update_product(&mut book.products, &photo(), "Switches"));
        assert!(!update_product(
            &mut book.products,
            &json!({"model":KEY,"name":"partial"}),
            "Other"
        ));
        let profile = book.profile(KEY).unwrap();
        assert_eq!(profile["name"], "New name");
        assert_eq!(profile["group"], "Switches");
        assert_eq!(profile["productId"], 7);
        assert_eq!(profile["subcategoryId"], 45);
        assert!(profile["icon"].as_str().unwrap().starts_with("./product/"));
        assert!(book.profile("demo.switch.wireless2").is_none());
    }

    #[test]
    fn revisions_are_not_interchangeable_and_catalogues_grant_no_access() {
        let mut book = Book {
            releases: published(&json!({"instances":[
                {"model":KEY,"type":URN},{"model":KEY,"type":URN},
                {"model":KEY,"type":"urn:miot-spec-v2:device:remote-control:0000A021:sample:2"},
                {"model":"bad/key","type":URN}
            ]}))
            .unwrap(),
            types: type_names(
                &json!({"result":[{"type":"urn:miot-spec-v2:device:remote-control:0000A021",
                "description":{"zh_cn":"遥控器","en":"Remote Control"}}]}),
            ),
            ..Default::default()
        };
        assert_eq!(book.releases.len(), 1);
        assert_eq!(book.releases[KEY].len(), 2);
        let p = book.profile(KEY).unwrap();
        assert_eq!(p["type"], "remote-control");
        assert_eq!(p["typeNames"]["zh_cn"], "遥控器");
        for key in ["urn", "pushAvailable", "specV2Access", "online", "actions"] {
            assert!(p.get(key).is_none())
        }
        book.releases
            .get_mut(KEY)
            .unwrap()
            .push("urn:miot-spec-v2:device:lamp:0000A001:sample:3".into());
        assert!(book.profile(KEY).unwrap()["type"].is_null());
    }

    #[test]
    fn phone_and_public_pictures_fall_back_without_exposing_their_urls() {
        let mut book = Book::default();
        update_product(&mut book.products, &photo(), "Switches");
        let item =
            mobile_record(&json!({"name":"Two buttons","icon":"/devices/switch.png"})).unwrap();
        book.mobile.insert(KEY.into(), item);
        let p = book.profile(KEY).unwrap();
        assert_eq!(p["name"], "Two buttons");
        assert_ne!(p["icon"], p["fallbackIcon"]);
        assert!(p["fallbackIcon"].is_string());
        assert!(!p.to_string().contains("https://"));
        for url in [
            "http://localhost/test",
            "//xiaomi.com.other.invalid/fake",
            "file:///tmp/test",
        ] {
            assert!(mobile_record(&json!({"icon":url})).is_none());
        }
        for value in ["", "../../icon", "a.b?raw", "a.b/c", "a..b", "not-a-model"] {
            assert!(!model_key(value))
        }
    }

    #[tokio::test]
    async fn phone_directory_reuses_one_local_photo_per_present_model() {
        let folder = tempfile::tempdir().unwrap();
        let mut catalog = json!({
            "devices": [
                {"model":KEY, "name":"Room A"},
                {"model":KEY, "name":"Room B"},
                {"model":"demo.bad.icon"}
            ],
            "products": {
                (KEY): {"icon":"/devices/switch.png", "name":"Remote"},
                "demo.bad.icon": {"icon":"https://example.invalid/not-a-photo"},
                "demo.not.present": {"icon":"/devices/unrelated.png"}
            }
        });
        ingest_mobile(Some(folder.path()), &mut catalog).await;
        assert!(catalog.get("products").is_none());
        assert_eq!(catalog["profiles"].as_object().unwrap().len(), 1);
        let profile = &catalog["profiles"][KEY];
        assert!(profile["icon"].as_str().unwrap().starts_with("./product/"));
        assert!(!catalog.to_string().contains("https://"));
        let disk = std::fs::read(folder.path().join(DB)).unwrap();
        let cached: Book = serde_json::from_slice(&disk).unwrap();
        assert_eq!(cached.mobile.len(), 1);
        assert_eq!(cached.profile(KEY).as_ref(), Some(profile));
        assert!(!String::from_utf8(disk).unwrap().contains("Room A"));
    }

    #[test]
    fn a_new_physical_model_can_be_looked_up_before_publication() {
        let key = "testmaker.seat.one";
        let mut b = Book::default();
        assert!(!b.missing(key, 10));
        let models = [
            json!({"model":key,"name":"Hall"}),
            json!({"model":"invalid?item"}),
        ];
        observe(models.iter());
        assert!(b.missing(key, 10));
        assert!(!b.missing("invalid?item", 10));
        b.misses.insert(key.into(), 10);
        assert!(!b.missing(key, 11));
        assert!(b.missing(key, DAY + 10));
    }

    #[test]
    fn offline_cache_retains_previous_products_and_expires_misses() {
        let folder = tempfile::tempdir().unwrap();
        let t = 20 * DAY;
        let mut book = Book {
            catalog_at: t,
            latest_at: t,
            specs_at: t,
            types_at: t,
            makers_at: t,
            ..Default::default()
        };
        book.releases.insert(KEY.into(), vec![URN.into()]);
        book.misses.insert(KEY.into(), t);
        persist(Some(folder.path()), &book);
        let bytes = std::fs::read(folder.path().join(DB)).unwrap();
        let read: Book = serde_json::from_slice(&bytes).unwrap();
        assert!(!read.missing(KEY, t + DAY - 1));
        assert!(read.missing(KEY, t + DAY));
        assert!(!read.due(t + DAY - 1));
        assert!(read.due(t + DAY));
        assert!(read.due(t - 1));
        assert_eq!(read.profile(KEY).unwrap()["type"], "remote-control");
    }
}
