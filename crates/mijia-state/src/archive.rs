//! Private, bounded local observation archive. The caller performs this work
//! on a blocking worker and handles storage failures separately from live reads.
use std::{
    env,
    fs::OpenOptions,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use mijia_service::{
    Error, Result,
    ports::HubIdentity,
    samples::{Archive, ArchivedHistory, ArchivedPoint, FaultMapping, HistoryQuery},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;

use crate::atomic;

mod timeline;
const DAY: u64 = 86_400_000;
const CHECKPOINT_MS: u64 = 5 * 60_000;
const QUERY_CAP: usize = 32_768;
const DB_NAME: &str = "history.sqlite3";

pub(crate) fn configured(root: PathBuf) -> Option<Arc<dyn Archive>> {
    let days = env::var_os("OH_MY_SAGE_HISTORY_DAYS")?;
    let days = days
        .to_str()
        .and_then(|v| v.parse().ok())
        .unwrap_or(u32::MAX);
    if days == 0 {
        return None;
    }
    let rows = env::var_os("OH_MY_SAGE_HISTORY_MAX_ROWS").map_or(200_000, |v| {
        v.to_str()
            .and_then(|s| s.parse().ok())
            .filter(|n| (1000..=1_000_000).contains(n))
            .unwrap_or(0)
    });
    scoped(root, days, rows)
}
pub(crate) fn scoped(root: PathBuf, days: u32, rows: u32) -> Option<Arc<dyn Archive>> {
    (days > 0).then(|| Arc::new(Database::new(root, days, rows)) as Arc<dyn Archive>)
}

struct Database {
    root: PathBuf,
    days: u32,
    max_rows: u32,
    conn: Mutex<Option<Connection>>,
}

fn stamp_sql(value: u64) -> rusqlite::Result<i64> {
    i64::try_from(value).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn from_sql(value: i64) -> rusqlite::Result<u64> {
    u64::try_from(value).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn storage<T>(_: T) -> Error {
    Error::Storage("history database unavailable")
}

fn open(root: &Path) -> Result<Connection> {
    atomic::directory(root)?;
    // macOS temporary directories can have symlinked system ancestors.
    // Check the private leaf first, then bind SQLite to the resolved root.
    #[cfg(unix)]
    let root = root.canonicalize().map_err(storage)?;
    let path = root.join(DB_NAME);
    if !atomic::regular_file(&path)? {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        if let Err(e) = options.open(&path)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(storage(e));
        }
        if !atomic::regular_file(&path)? {
            return Err(storage(()));
        }
    }
    for suffix in ["-journal", "-wal", "-shm"] {
        atomic::regular_file(&root.join(format!("{DB_NAME}{suffix}")))?;
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(storage)?;
    db.busy_timeout(Duration::from_secs(2)).map_err(storage)?;
    db.execute_batch(
        "
        PRAGMA trusted_schema=OFF;
        PRAGMA temp_store=MEMORY;
        PRAGMA journal_mode=WAL;
        PRAGMA synchronous=NORMAL;
        PRAGMA journal_size_limit=16777216;
        PRAGMA wal_autocheckpoint=512;
        BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS samples(
            seq INTEGER PRIMARY KEY, hub BLOB NOT NULL, did TEXT NOT NULL,
            siid INTEGER NOT NULL, piid INTEGER NOT NULL,
            stamp INTEGER NOT NULL, read_at INTEGER NOT NULL, observed INTEGER,
            event INTEGER NOT NULL, name TEXT, unit TEXT,
            scalar TEXT NOT NULL, mapped_false INTEGER NOT NULL
        ) STRICT;
        CREATE INDEX IF NOT EXISTS device_window ON samples(hub,did,stamp);
        CREATE INDEX IF NOT EXISTS last_port ON samples(hub,did,siid,piid,stamp);
        CREATE INDEX IF NOT EXISTS expiry ON samples(stamp);
        CREATE TABLE IF NOT EXISTS activity(
            seq INTEGER PRIMARY KEY, hub BLOB NOT NULL, stamp INTEGER NOT NULL,
            body TEXT NOT NULL, UNIQUE(hub,stamp,body)
        ) STRICT;
        CREATE INDEX IF NOT EXISTS activity_time ON activity(stamp);
        CREATE INDEX IF NOT EXISTS hub_activity_time ON activity(hub,stamp);
        CREATE INDEX IF NOT EXISTS sample_time ON samples(hub,stamp);
        CREATE TABLE IF NOT EXISTS cutoffs(
            hub BLOB PRIMARY KEY, evicted INTEGER NOT NULL
        ) STRICT;
        CREATE TABLE IF NOT EXISTS activity_cutoffs(
            hub BLOB PRIMARY KEY, evicted INTEGER NOT NULL
        ) STRICT;
        CREATE TABLE IF NOT EXISTS gap_details(
            hub BLOB NOT NULL, stamp INTEGER NOT NULL, start INTEGER NOT NULL,
            source TEXT NOT NULL, PRIMARY KEY(hub,stamp)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS archive_migrations(version INTEGER PRIMARY KEY) STRICT;
        INSERT OR IGNORE INTO activity_cutoffs SELECT hub,evicted FROM cutoffs WHERE NOT EXISTS(SELECT 1 FROM archive_migrations WHERE version=11);
        INSERT OR IGNORE INTO archive_migrations VALUES (11);
        COMMIT;
    ",
    )
    .map_err(storage)?;
    Ok(db)
}

impl Database {
    fn new(root: PathBuf, days: u32, max_rows: u32) -> Self {
        Self {
            root,
            days,
            max_rows,
            conn: Mutex::new(None),
        }
    }

    fn run<T>(&self, work: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Result<T> {
        if !(1..=365).contains(&self.days) || self.max_rows == 0 {
            return Err(Error::Invalid("history retention configuration"));
        }
        let mut conn = self.conn.lock().map_err(storage)?;
        if conn.is_none() {
            *conn = Some(open(&self.root)?);
        }
        work(conn.as_mut().unwrap()).map_err(storage)
    }

    fn cutoff(&self, now: u64) -> u64 {
        now.saturating_sub(DAY * u64::from(self.days))
    }

    fn prune(&self, db: &Connection, cutoff: u64) -> rusqlite::Result<()> {
        db.execute("DELETE FROM samples WHERE stamp<?1", [stamp_sql(cutoff)?])?;
        db.execute("DELETE FROM cutoffs WHERE evicted<?1", [stamp_sql(cutoff)?])?;
        // The sequence window caps the database across all paired hubs. Use an
        // indexed high-water mark, not COUNT(*) on every event transaction.
        let last: i64 =
            db.query_row("SELECT coalesce(max(seq),0) FROM samples", [], |r| r.get(0))?;
        let drop_until = last - i64::from(self.max_rows);
        if drop_until > 0 {
            db.execute(
                "INSERT INTO cutoffs SELECT hub,max(stamp) FROM samples WHERE seq<=?1 GROUP BY hub
                 ON CONFLICT(hub) DO UPDATE SET evicted=max(evicted,excluded.evicted)",
                [drop_until],
            )?;
            db.execute("DELETE FROM samples WHERE seq<=?1", [drop_until])?;
        }
        Ok(())
    }
}

impl Archive for Database {
    fn record_events(&self, hub: HubIdentity, rows: Vec<Value>, now: u64) -> Result<()> {
        self.add_events(hub, rows, now)
    }
    fn timeline(&self, hub: HubIdentity, args: &Value, now: u64) -> Result<Value> {
        self.window(hub, args, now)
    }
    fn append(&self, hub: HubIdentity, rows: Vec<ArchivedPoint>, now: u64) -> Result<()> {
        let cutoff = self.cutoff(now);
        self.run(|db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            {
                let mut previous = tx.prepare_cached(
                    "SELECT stamp, scalar IS ?6 AND unit IS ?7 AND event=?8 AND mapped_false=?9
                     FROM samples WHERE hub=?1 AND did=?2 AND siid=?3 AND piid=?4 AND stamp<=?5
                     ORDER BY stamp DESC,seq DESC LIMIT 1",
                )?;
                let mut insert = tx.prepare_cached(
                    "INSERT INTO samples(hub,did,siid,piid,stamp,read_at,observed,event,
                        name,unit,scalar,mapped_false) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                )?;
                for p in rows {
                    let stamp = p.observed_at.unwrap_or(p.read_at);
                    if stamp < cutoff || !(p.value.is_number() || p.value.is_boolean()) {
                        continue;
                    }
                    let value = p.value.to_string();
                    let prior = previous
                        .query_row(
                            params![
                                &hub.0[..],
                                p.did,
                                p.siid,
                                p.piid,
                                stamp_sql(stamp)?,
                                value,
                                p.unit,
                                p.event,
                                p.fault_mapping as u8
                            ],
                            |row| Ok((from_sql(row.get(0)?)?, row.get::<_, bool>(1)?)),
                        )
                        .optional()?;
                    let heartbeat = if p.did.starts_with("vrf:") {
                        6 * CHECKPOINT_MS
                    } else {
                        CHECKPOINT_MS
                    };
                    if prior.is_some_and(|(t, same)| same && stamp - t < heartbeat) {
                        continue;
                    }
                    insert.execute(params![
                        &hub.0[..],
                        p.did,
                        p.siid,
                        p.piid,
                        stamp_sql(stamp)?,
                        stamp_sql(p.read_at)?,
                        p.observed_at.map(stamp_sql).transpose()?,
                        p.event,
                        p.name,
                        p.unit,
                        value,
                        p.fault_mapping as u8
                    ])?;
                }
            }
            self.prune(&tx, cutoff)?;
            tx.commit()
        })
    }

    fn load(&self, hub: HubIdentity, q: &HistoryQuery) -> Result<ArchivedHistory> {
        let cutoff = self.cutoff(q.now);
        self.run(|db| {
            // Data normally expires on append. An idle archive needs pruning
            // only when an indexed seek finds expired data. Release the writer
            // before decoding the requested window.
            if db.query_row("SELECT EXISTS(SELECT 1 FROM samples WHERE stamp<?1)", [stamp_sql(cutoff)?], |row| row.get::<_,bool>(0))? {
                let cleanup = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                self.prune(&cleanup, cutoff)?;
                cleanup.commit()?;
            }
            let tx = db.transaction()?;
            let evicted = tx
                .query_row(
                    "SELECT evicted FROM cutoffs WHERE hub=?1",
                    [&hub.0[..]],
                    |r| from_sql(r.get(0)?),
                )
                .optional()?;
            let event_gap_at = tx.query_row(
                "SELECT stamp FROM gap_details WHERE hub=?1 AND stamp BETWEEN ?2 AND ?3 AND source IN ('all','properties') ORDER BY stamp DESC LIMIT 1",
                params![&hub.0[..], stamp_sql(q.since.max(cutoff))?,stamp_sql(q.now)?],
                |row| from_sql(row.get(0)?),
            ).optional()?;
            let mut points = Vec::new();
            {
                let mut stmt = tx.prepare_cached(
                    "SELECT siid,piid,read_at,observed,event,name,unit,scalar,mapped_false
                     FROM samples INDEXED BY device_window WHERE hub=?1 AND did=?2
                     AND stamp BETWEEN ?3 AND ?4 AND (?5 IS NULL OR siid=?5)
                     AND (?6 IS NULL OR piid=?6)
                     ORDER BY stamp DESC,seq DESC LIMIT ?7",
                )?;
                let mut rows = stmt.query(params![
                    &hub.0[..],
                    q.did,
                    stamp_sql(q.since.max(cutoff))?,
                    stamp_sql(q.now)?,
                    q.siid,
                    q.piid,
                    QUERY_CAP as i64 + 1
                ])?;
                while let Some(row) = rows.next()? {
                    let raw = row.get::<_, String>(7)?;
                    let value: Value =
                        serde_json::from_str(&raw).map_err(|_| rusqlite::Error::InvalidQuery)?;
                    if !(value.is_boolean() || value.is_number()) || raw.len() > 64 {
                        return Err(rusqlite::Error::InvalidQuery);
                    }
                    points.push(ArchivedPoint {
                        did: q.did.clone(),
                        siid: row.get(0)?,
                        piid: row.get(1)?,
                        read_at: from_sql(row.get(2)?)?,
                        observed_at: row.get::<_, Option<i64>>(3)?.map(from_sql).transpose()?,
                        event: row.get(4)?,
                        name: row.get(5)?,
                        unit: row.get(6)?,
                        value,
                        // Backward-compatible tags in the original integer column.
                        fault_mapping: match row.get::<_, u8>(8)? {
                            0 => FaultMapping::None,
                            1 => FaultMapping::FromFalse,
                            2 => FaultMapping::ActiveWithoutCode,
                            _ => return Err(rusqlite::Error::InvalidQuery),
                        },
                    });
                }
            }
            tx.commit()?;
            let retention_limited = q.since < cutoff
                || evicted.is_some_and(|t| t >= q.since)
                || points.len() > QUERY_CAP;
            points.truncate(QUERY_CAP);
            points.reverse();
            Ok(ArchivedHistory {
                points,
                retention_limited,
                event_gap_at,
                days: self.days,
                max_rows: self.max_rows,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mijia_service::{
        inventory::Inventory,
        ports::{Clock, Hub, HubReader, Lease, Models, Operation, ReadMethod, WriteMethod},
        telemetry::{Reader, Telemetry},
    };
    use serde_json::json;

    const HUB: HubIdentity = HubIdentity([7; 32]);
    const OTHER: HubIdentity = HubIdentity([8; 32]);

    fn point(at: u64, value: Value) -> ArchivedPoint {
        ArchivedPoint::from_reading(&json!({"did":"lamp","siid":2,"piid":1,
            "value":value,"readAt":at,"source":"hub","name":"on"}))
        .unwrap()
    }

    fn query(now: u64) -> HistoryQuery {
        HistoryQuery::parse(&json!({"did":"lamp","minutes":10080}), now).unwrap()
    }

    #[test]
    fn property_queue_gap_survives_reopen_and_is_scoped_to_hub_and_window() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        let db = Database::new(root.clone(), 30, 200_000);
        db.record_events(
            HUB,
            vec![json!({"kind":"gap","at":DAY,"from":DAY,"source":"properties"})],
            DAY,
        )
        .unwrap();
        drop(db);
        let db = Database::new(root, 30, 200_000);
        assert_eq!(db.load(HUB, &query(DAY)).unwrap().event_gap_at, Some(DAY));
        assert_eq!(db.load(OTHER, &query(DAY)).unwrap().event_gap_at, None);
        assert_eq!(db.load(HUB, &query(10 * DAY)).unwrap().event_gap_at, None);
    }

    #[test]
    fn records_changes_and_checkpoints_and_limits_the_retained_window() {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::new(temp.path().join("private"), 1, 3);
        let t = 2 * DAY;
        let checkpoint = t + CHECKPOINT_MS;
        db.append(
            HUB,
            vec![
                point(t, json!(false)),
                point(t + 1, json!(false)),
                point(t + 2, json!(false)),
                point(checkpoint, json!(false)),
                point(checkpoint + 1, json!(true)),
            ],
            checkpoint + 1,
        )
        .unwrap();
        let retained = db.load(HUB, &query(checkpoint + 1)).unwrap();
        assert_eq!(retained.points.len(), 3);
        assert_eq!(retained.points[0].read_at, t);
        assert_eq!(retained.points[1].read_at, checkpoint);
        assert_eq!(retained.points[2].value, true);
        assert!(retained.retention_limited);
        db.append(
            HUB,
            vec![point(checkpoint + 2, json!(false))],
            checkpoint + 2,
        )
        .unwrap();
        let recent =
            HistoryQuery::parse(&json!({"did":"lamp","minutes":10}), checkpoint + 2).unwrap();
        let retained = db.load(HUB, &recent).unwrap();
        assert_eq!(retained.points.len(), 3);
        assert!(retained.retention_limited);
        assert_eq!(retained.points[0].read_at, checkpoint);
        assert!(
            db.load(HUB, &query(checkpoint + 3 + DAY))
                .unwrap()
                .points
                .is_empty()
        );
        assert!(
            db.load(HUB, &query(checkpoint + 2))
                .unwrap()
                .points
                .is_empty()
        );
    }

    struct Peer;
    impl Clock for Peer {
        fn millis(&self) -> u64 {
            DAY
        }
    }
    impl Reader for Peer {
        fn identity(&self) -> HubIdentity {
            HUB
        }
        fn fetch(&self, _: Value) -> Operation<'_, Value> {
            panic!("history must not request live properties")
        }
    }

    struct Fixture(bool);
    impl Reader for Fixture {
        fn native_hub(&self) -> bool {
            true
        }
        fn identity(&self) -> HubIdentity {
            HUB
        }
        fn fetch(&self, request: Value) -> Operation<'_, Value> {
            Box::pin(async move {
                match request["op"].as_str() {
                    Some("read") => Ok(json!({"items":[
                        {"did":"fountain","siid":2,"piid":1,"transport":"native_mips","source":"hub","value":self.0}
                    ]})),
                    Some("events") => Ok(json!({"cursor":"next","items":[
                        {"did":"fountain","siid":2,"piid":1,"transport":"native_mips","source":"hub_event","value":self.0,"observedAt":DAY-10},
                        {"did":"other","siid":2,"piid":1,"transport":"native_mips","source":"hub_event","value":42,"observedAt":DAY-1}
                    ]})),
                    _ => panic!("unexpected reader operation"),
                }
            })
        }
    }
    impl HubReader for Fixture {
        fn read(&self, method: ReadMethod, _: Value, _: Duration) -> Operation<'_, Value> {
            assert_eq!(method, ReadMethod::GetDevList);
            Box::pin(async {
                Ok(
                    json!({"devList":{"fountain":{"urn":"urn:test:fixture","online":true,
                 "model":"xiaomi.pet_waterer.70m2"}}}),
                )
            })
        }
    }
    impl Hub for Fixture {
        fn identity(&self) -> Option<HubIdentity> {
            Some(HUB)
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn close(&self) -> Operation<'_, ()> {
            panic!("no close")
        }
        fn write(&self, _: WriteMethod, _: Value, _: Duration) -> Operation<'_, Value> {
            panic!("no writes")
        }
    }
    impl Models for Fixture {
        fn definition(&self, _: String) -> Operation<'_, Arc<Value>> {
            Box::pin(async {
                Ok(Arc::new(json!({"services":[{
                    "iid":2,"type":"urn:miot-spec-v2:service:pet-drinking-fountain:1",
                    "properties":[{"iid":1,"type":"urn:miot-spec-v2:property:fault:1","format":"uint8",
                       "access":["read","notify"],"value-list":[{"value":0,"description":"No Faults"}]}]
                }]})))
            })
        }
    }

    #[tokio::test]
    async fn local_events_and_uncached_reads_are_archived_once_with_normalization() {
        for active in [true, false] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("private");
            let args = json!({"did":"fountain"});
            {
                let db = Arc::new(Database::new(root.clone(), 30, 200_000));
                let peer = Arc::new(Fixture(active));
                let inv = Inventory::new(
                    Lease {
                        hub: peer.clone(),
                        generation: 1,
                    },
                    Arc::new(Peer),
                    peer.clone(),
                );
                inv.definition("urn:test:fixture").await.unwrap();
                let service =
                    Telemetry::new(Arc::new(Peer), Some(peer), Some(HUB)).with_archive(Some(db));
                assert_eq!(service.events(&inv, "").await.unwrap(), "next");
                for max_age in [0, 30] {
                    let result = service
                        .snapshot(
                            &inv,
                            &json!({}),
                            &json!({"device":"fountain",
                    "properties":["2/1"],"maxAgeSeconds":max_age}),
                            false,
                        )
                        .await
                        .unwrap();
                    let property = &result["devices"][0]["properties"][0];
                    if active {
                        assert_eq!(property["value"], true);
                        assert_eq!(property["dtype"], "bool");
                        assert_eq!(property["declaredDtype"], "uint8");
                        assert_eq!(property["faultActive"], true);
                        assert_eq!(property["faultCodeKnown"], false);
                        assert_eq!(
                            result["diagnostics"]["summary"]["issueCounts"]["fault_signal"],
                            1
                        );
                    } else {
                        assert_eq!(property["mappedFromFalse"], true);
                        assert_eq!(property["value"], 0);
                    }
                    assert_eq!(property["cached"] == true, max_age == 30);
                    assert_eq!(result["complete"], true);
                }
                let report = service.history(&args).await.unwrap();
                assert_eq!(report["total"], 2);
                assert_eq!(report["retention"]["archivePoints"], 2);
            }
            let reopened = Telemetry::new(Arc::new(Peer), Some(Arc::new(Peer)), Some(HUB))
                .with_archive(Some(Arc::new(Database::new(root, 30, 200_000))));
            let result = reopened.history(&args).await.unwrap();
            assert_eq!(result["total"], 2);
            assert_eq!(result["readings"][0]["source"], "hub_event");
            assert_eq!(result["readings"][1]["source"], "hub");
            for row in result["readings"].as_array().unwrap() {
                if active {
                    assert_eq!(row["value"], true);
                    assert_eq!(row["faultCodeKnown"], false);
                    assert_eq!(row["faultActive"], true);
                    assert_eq!(row["declaredDtype"], "uint8");
                } else {
                    assert_eq!(row["mappedFromFalse"], true);
                }
            }
            assert_eq!(
                reopened.history(&json!({"did":"other"})).await.unwrap()["total"],
                0
            );
        }
    }

    #[tokio::test]
    async fn reopen_respects_device_binding_hub_identity_and_original_event_time() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        {
            let db = Database::new(root.clone(), 30, 200_000);
            let mut event = point(DAY - 1, json!(false));
            event.observed_at = Some(DAY - 30);
            event.event = true;
            let mut other = point(DAY, json!(2));
            other.piid = 2;
            db.append(HUB, vec![event, point(DAY - 2, json!(true)), other], DAY)
                .unwrap();
            db.append(OTHER, vec![point(DAY, json!(15))], DAY).unwrap();
        }
        let db = Arc::new(Database::new(root, 30, 200_000));
        let restored = db.load(OTHER, &query(DAY)).unwrap();
        assert_eq!(restored.points.len(), 1);
        assert_eq!(restored.points[0].value, 15);
        let args = json!({"did":"lamp","siid":2,"piid":1});
        for binding in [None, Some(OTHER), Some(HUB)] {
            let service = Telemetry::new(Arc::new(Peer), Some(Arc::new(Peer)), binding)
                .with_archive(Some(db.clone()));
            let report = service.history(&args).await.unwrap();
            if binding == Some(HUB) {
                assert_eq!(report["total"], 2);
                assert_eq!(report["sampledFrom"], DAY - 30);
                assert_eq!(report["readings"][0]["source"], "hub_event");
                assert_eq!(report["readings"][1]["value"], true);
                assert_eq!(report["historySource"], "sqlite_and_session");
            } else {
                assert_eq!(report["historyArchive"]["enabled"], false);
                assert_eq!(report["total"], 0);
            }
        }
    }

    #[tokio::test]
    async fn unusable_store_reports_degradation_without_replacing_bad_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        atomic::directory(&root).unwrap();
        let path = root.join(DB_NAME);
        std::fs::write(&path, b"preserve corrupt file").unwrap();
        let db = Database::new(root, 30, 200_000);
        let telemetry = Telemetry::new(Arc::new(Peer), Some(Arc::new(Peer)), Some(HUB))
            .with_archive(Some(Arc::new(db)));
        let result = telemetry.history(&json!({"did":"lamp"})).await.unwrap();
        assert_eq!(result["archiveUnavailable"], true);
        assert_eq!(result["complete"], false);
        assert!(!result.to_string().contains("preserve"));
        assert_eq!(std::fs::read(&path).unwrap(), b"preserve corrupt file");
    }

    #[cfg(unix)]
    #[test]
    fn private_mode_and_symlink_checks_cover_main_and_sidecar_paths() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        let db = Database::new(root.clone(), 1, 1000);
        db.append(HUB, vec![point(DAY, json!(false))], DAY).unwrap();
        let path = root.join(DB_NAME);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
        drop(db);
        let link = root.join("history.sqlite3-wal");
        symlink(&path, &link).unwrap();
        assert!(open(&root).is_err());
        std::fs::remove_file(&link).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(open(&root).is_err());
    }
}
