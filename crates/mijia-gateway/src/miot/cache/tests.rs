use super::*;
use crate::miot::Miot;
use mijia_service::ports::Models;
use serde_json::json;

struct Temporary(PathBuf);
impl Temporary {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("sage-model-{:x}", OsRng.next_u64()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MODEL: &str = "urn:miot-spec-v2:device:light:0000A001:fixture:1";
fn spec() -> Value {
    json!({"type":MODEL,"services":[{"iid":2,"type":"urn:miot-spec-v2:service:light:00007802:fixture:1",
        "properties":[{"iid":1,"type":"urn:miot-spec-v2:property:on:00000006:fixture:1",
            "description":"开关","format":"bool","access":["read","write"]}]}]})
}

#[tokio::test]
async fn offline_first_after_reopening_root() {
    let tmp = Temporary::new();
    let root = tmp.0.join("private");
    let model = spec();
    assert!(load(&root, MODEL).is_none());
    save(&root, MODEL, &model).unwrap();
    // No HTTP fallback can succeed in this test.
    let mut second = Miot::new().unwrap().with_cache(root.clone());
    second.client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap())
        .build()
        .unwrap();
    assert_eq!(*second.cached(MODEL.into()).await.unwrap(), model);
    assert_eq!(*second.definition(MODEL.into()).await.unwrap(), model);
    let path = root.join(FOLDER).join(filename(MODEL));
    let other = format!("{MODEL}:revision");
    fs::rename(&path, root.join(FOLDER).join(filename(&other))).unwrap();
    assert!(load(&root, &other).is_none());
    assert!(matches!(
        second.cached(MODEL.into()).await,
        Err(mijia_service::Error::Unavailable("model not cached"))
    ));
    assert!(matches!(
        second.cached("not a model".into()).await,
        Err(mijia_service::Error::Invalid(_))
    ));
    assert!(load(&root, MODEL).is_none());
}

#[test]
fn invalid_or_private_records_are_not_saved() {
    let tmp = Temporary::new();
    let root = tmp.0.join("private");
    for (ptr, v) in [
        ("/type", json!("different")),
        ("/services", json!([])),
        ("/services/0/iid", json!(-1)),
        ("/services/0/properties", json!([{"iid":1},{"iid":1}])),
        ("/services/0/properties", json!([{"iid":1,"DID":"fixture"}])),
        (
            "/services/0/properties/0/format",
            json!({"token":"private"}),
        ),
    ] {
        let mut model = spec();
        *model.pointer_mut(ptr).unwrap() = v;
        assert!(save(&root, MODEL, &model).is_none());
    }
    let mut missing = spec();
    missing.as_object_mut().unwrap().shift_remove("type");
    assert!(save(&root, MODEL, &missing).is_none());
    let unversioned = MODEL.trim_end_matches(":1");
    missing["type"] = json!(unversioned);
    assert!(save(&root, unversioned, &missing).is_none());
    assert!(save(Path::new("relative"), MODEL, &spec()).is_none());
    assert!(!root.exists());
}

#[test]
fn stale_entries_can_be_updated_but_not_future_dated_ones() {
    let tmp = Temporary::new();
    let root = tmp.0.join("private");
    publish(&root, MODEL, &spec(), now().unwrap() - TTL).unwrap();
    assert!(load(&root, MODEL).is_none());
    save(&root, MODEL, &spec()).unwrap();
    assert_eq!(load(&root, MODEL), Some(spec()));
    let future = tmp.0.join("future");
    publish(&future, MODEL, &spec(), now().unwrap() + TTL).unwrap();
    assert!(load(&future, MODEL).is_none());
}

#[test]
fn corruption_oversized_entries_and_unrelated_files_are_never_hits_or_overwritten() {
    let tmp = Temporary::new();
    let root = tmp.0.join("private");
    save(&root, MODEL, &spec()).unwrap();
    let path = root.join(FOLDER).join(filename(MODEL));
    let bytes = fs::read_to_string(&path).unwrap();
    let mut restamped: Value = serde_json::from_str(&bytes).unwrap();
    restamped["saved"] = json!(now().unwrap() - 120);
    for invalid in [
        restamped.to_string(),
        bytes.replace("开关", "bad"),
        String::from("unrelated"),
    ] {
        fs::write(&path, &invalid).unwrap();
        assert!(load(&root, MODEL).is_none());
        assert!(save(&root, MODEL, &spec()).is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    }
    File::create(&path).unwrap().set_len(MAX_FILE + 1).unwrap();
    assert!(load(&root, MODEL).is_none());
    assert!(room(path.parent().unwrap(), &root.join("new"), MAX_BYTES).is_none());
    let mut large = spec();
    large["description"] = json!("x".repeat(MAX_DEFINITION));
    assert!(save(&root, MODEL, &large).is_none());
}

#[test]
fn concurrent_saves_leave_one_valid_private_file() {
    let tmp = Temporary::new();
    let root = tmp.0.join("private");
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| save(&root, MODEL, &spec()).unwrap());
        }
    });
    assert_eq!(fs::read_dir(root.join(FOLDER)).unwrap().count(), 1);
    assert_eq!(load(&root, MODEL), Some(spec()));
}

#[cfg(unix)]
#[test]
fn links_and_non_private_files_cannot_be_used_as_models() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let tmp = Temporary::new();
    let root = tmp.0.join("private");
    let redirected = tmp.0.join("redirect");
    save(&root, MODEL, &spec()).unwrap();
    symlink(&root, &redirected).unwrap();
    assert!(load(&redirected, MODEL).is_none());
    assert!(save(&redirected, MODEL, &spec()).is_none());
    let path = root.join(FOLDER).join(filename(MODEL));
    let original = tmp.0.join("regular");
    fs::rename(&path, &original).unwrap();
    symlink(&original, &path).unwrap();
    assert!(load(&root, MODEL).is_none());
    assert!(save(&root, MODEL, &spec()).is_none());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&original, &path).unwrap();
    assert!(load(&root, MODEL).is_none());
    assert!(save(&root, MODEL, &spec()).is_none());
    fs::remove_file(&path).unwrap();
    fs::rename(&original, &path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(load(&root, MODEL).is_none());
    assert!(save(&root, MODEL, &spec()).is_none());
}
