//! UTC epoch windows scoped to the same pinned hub as the numeric archive.
//! Stable keyset pagination. No device names, secrets, event arguments or free text.
use super::*;
use serde_json::json;
const BAD: Error = Error::Invalid("invalid history cursor or filter");
fn valid(v: &Value) -> bool {
    let field = |k: &str| {
        v[k].as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
    };
    let number = |k: &str| v[k].as_u64().is_some_and(|n| n > 0 && n <= u32::MAX as u64);
    let Some(m) = v.as_object() else { return false };
    match v["kind"].as_str() {
        Some("signal") => {
            m.len() == 6 && field("did") && field("eventId") && number("eiid") && number("siid")
        }
        Some("receipt" | "input") => m.len() == 4 && field("rule") && field("nodeId"),
        Some("link") => m.len() == 5 && field("rule") && field("source") && field("target"),
        Some("gap") => {
            (m.len() == 2 && m.contains_key("at"))
                || (m.len() == 4
                    && matches!(
                        v["source"].as_str(),
                        Some("all" | "signals" | "logs" | "properties")
                    )
                    && v["from"]
                        .as_u64()
                        .zip(v["at"].as_u64())
                        .is_some_and(|(f, a)| f <= a))
        }
        _ => false,
    }
}
impl Database {
    pub(super) fn add_events(&self, hub: HubIdentity, rows: Vec<Value>, now: u64) -> Result<()> {
        if rows.len() > 8192
            || !rows
                .iter()
                .all(|v| v["at"].as_u64().is_some_and(|n| n <= now) && valid(v))
        {
            return Err(BAD);
        }
        let cutoff = self.cutoff(now);
        self.run(|db|{
            let tx=db.transaction()?;
            {
                let mut insert=tx.prepare_cached("INSERT OR IGNORE INTO activity(hub,stamp,body) VALUES(?,?,?)")?;
                for r in rows{
                    let at=r["at"].as_u64().unwrap();
                    if at<cutoff {continue}
                    // Preserve the compact legacy row so pre-1.1 images can still read this volume.
                    if r["kind"]=="gap" && r.get("source").is_some() {
                        tx.execute("INSERT INTO gap_details(hub,stamp,start,source) VALUES(?,?,?,?) ON CONFLICT(hub,stamp) DO UPDATE SET start=min(start,excluded.start),source=CASE WHEN source=excluded.source THEN source ELSE 'all' END",params![&hub.0[..],stamp_sql(at)?,stamp_sql(r["from"].as_u64().unwrap())?,r["source"].as_str()])?;
                        insert.execute(params![&hub.0[..],stamp_sql(at)?,json!({"kind":"gap","at":at}).to_string()])?;
                    }else{insert.execute(params![&hub.0[..],stamp_sql(at)?,r.to_string()])?;}
                }
            }
            tx.execute("DELETE FROM activity WHERE stamp<?1",[stamp_sql(cutoff)?])?;
            tx.execute("DELETE FROM gap_details WHERE stamp<?1",[stamp_sql(cutoff)?])?;
            tx.execute("DELETE FROM activity_cutoffs WHERE evicted<?1",[stamp_sql(cutoff)?])?;
            let limit=self.max_rows.min(250_000);
            let drop_until:i64=tx.query_row("SELECT coalesce(max(seq),0)-?1 FROM activity",[limit],|r|r.get(0))?;
            if drop_until>0{
                tx.execute("INSERT INTO activity_cutoffs SELECT hub,max(stamp) FROM activity WHERE seq<=?1 GROUP BY hub ON CONFLICT(hub) DO UPDATE SET evicted=max(evicted,excluded.evicted)",[drop_until])?;
                tx.execute("DELETE FROM gap_details WHERE (hub,stamp) IN (SELECT hub,stamp FROM activity WHERE seq<=?1 AND json_extract(body,'$.kind')='gap')",[drop_until])?;
                tx.execute("DELETE FROM activity WHERE seq<=?1",[drop_until])?;
            }
            tx.commit()
        })
    }
    pub(super) fn window(&self, hub: HubIdentity, args: &Value, now: u64) -> Result<Value> {
        let minutes = args["minutes"].as_u64().unwrap_or(1440);
        let limit = args["limit"].as_u64().unwrap_or(500);
        if !(1..=525600).contains(&minutes) || !(1..=500).contains(&limit) {
            return Err(BAD);
        }
        let energy = args["section"] == "energy";
        let activity = !energy && args["property"] == "events";
        let did = args["device"].as_str();
        let (end, before, seq) = if let Some(cursor) = args["cursor"].as_str() {
            let parts = cursor
                .split('.')
                .map(str::parse::<u64>)
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|_| BAD)?;
            let [end, before, seq] = parts[..] else {
                return Err(BAD);
            };
            if end > now || before > end || seq > i64::MAX as u64 {
                return Err(BAD);
            }
            (end, before, seq)
        } else {
            (now, now, i64::MAX as u64)
        };
        let start = end.saturating_sub(minutes * 60_000);
        let since = start.max(self.cutoff(now));
        self.run(|db|{
            let lost=db.query_row(if activity {"SELECT evicted FROM activity_cutoffs WHERE hub=?1"}else{"SELECT evicted FROM cutoffs WHERE hub=?1"},[&hub.0[..]],|r|from_sql(r.get(0)?)).optional()?;
            let sql=if activity{
                "SELECT stamp,seq,body FROM activity WHERE hub=?1 AND stamp>=?2 AND (stamp,seq)<(?3,?4) AND (?5 IS NULL OR json_extract(body,'$.did')=?5 OR json_extract(body,'$.kind')='gap') ORDER BY stamp DESC,seq DESC LIMIT ?6"
            }else{
                "SELECT stamp,seq,did,siid,piid,name,unit,scalar,event FROM samples WHERE hub=?1 AND stamp>=?2 AND (stamp,seq)<(?3,?4) AND (?5 IS NULL OR did=?5) AND (?7=0 OR name IN ('electric-power','power-consumption','electric-energy','energy-consumption','active-power','power')) ORDER BY stamp DESC,seq DESC LIMIT ?6"
            };
            let mut stmt=db.prepare_cached(sql)?;
            let common=params![&hub.0[..],stamp_sql(since)?,stamp_sql(before)?,stamp_sql(seq)?,did,limit as i64+1,energy];
            let mut page=stmt.query(&common[..if activity{6}else{7}])?;
            let mut rows=vec![];
            let mut next=None;
            let mut boundary=None;
            while let Some(r)=page.next()?{
                if rows.len()==limit as usize{next=boundary;break}
                let (ts,id):(i64,i64)=(r.get(0)?,r.get(1)?);
                boundary=Some(format!("{end}.{ts}.{id}"));
                if activity{
                    let raw=serde_json::from_str::<Value>(&r.get::<_,String>(2)?).map_err(|_|rusqlite::Error::InvalidQuery)?;
                    if !valid(&raw)||raw["at"]!=ts{return Err(rusqlite::Error::InvalidQuery)}
                    let mut item=raw;
                    if item["kind"]=="gap"{
                        let meta=db.query_row("SELECT start,source FROM gap_details WHERE hub=? AND stamp=?",params![&hub.0[..],ts],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()?;
                        let (start,kind)=meta.unwrap_or((ts,String::from("all")));
                        item["source"]=json!(kind);
                        item["from"]=json!(start);
                        if !valid(&item){return Err(rusqlite::Error::InvalidQuery)}
                    }
                    rows.push(item);
                }else{
                    let value=serde_json::from_str::<Value>(&r.get::<_,String>(7)?).map_err(|_|rusqlite::Error::InvalidQuery)?;
                    if !value.is_number()&&!value.is_boolean(){return Err(rusqlite::Error::InvalidQuery)}
                    rows.push(json!({"did":r.get::<_,String>(2)?,"siid":r.get::<_,u32>(3)?,"piid":r.get::<_,u32>(4)?,
                     "name":r.get::<_,Option<String>>(5)?,"unit":r.get::<_,Option<String>>(6)?,"value":value,"observedAt":ts,"event":r.get::<_,bool>(8)?}));
                }
            }
            Ok(json!({"from":start,"to":end,"items":rows,"cursor":next,"timeZone":"UTC+08:00","newestFirst":true,"retentionLimited":start<since||lost.is_some_and(|v|v>=start)}))
        })
    }
}
#[test]
fn stable_pages_isolated_redacted() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::new(temp.path().join("private"), 30, 5000);
    let h = HubIdentity([9; 32]);
    let event = json!({"kind":"signal","at":123,"did":"a","siid":2,"eiid":1,"eventId":"s.1"});
    db.add_events(
        h,
        vec![event.clone(), event.clone(), json!({"kind":"gap","at":123})],
        130,
    )
    .unwrap();
    let mut bad = event.clone();
    bad["text"] = json!("private");
    assert!(db.add_events(h, vec![bad], 130).is_err());
    let fixed = db
        .window(
            h,
            &json!({"property":"events","cursor":"123.123.9223372036854775807"}),
            180,
        )
        .unwrap();
    assert_eq!(fixed["to"], 123);
    assert_eq!(fixed["items"].as_array().unwrap().len(), 2);
    let mut q = json!({"property":"events","limit":1});
    let v = db.window(h, &q, 130).unwrap();
    assert_eq!(v["items"][0]["kind"], "gap");
    q["cursor"] = v["cursor"].clone();
    let v = db.window(h, &q, 170).unwrap();
    assert_eq!(v["to"], 130);
    assert_eq!(v["items"], json!([event]));
    assert!(v["cursor"].is_null());
    assert_eq!(
        db.window(HubIdentity([8; 32]), &q, 170).unwrap()["items"],
        json!([])
    );
    assert_eq!(
        db.window(h, &json!({"section":"energy"}), 170).unwrap()["items"],
        json!([])
    );
}

#[test]
fn active_event_limits_do_not_discard_numeric_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::new(dir.path().join("private"), 30, 2);
    let h = HubIdentity([5; 32]);
    let gap = |from, at, src: &str| json!({"kind":"gap","from":from,"at":at,"source":src});
    db.add_events(
        h,
        vec![
            gap(1, 2, "signals"),
            gap(3, 6, "signals"),
            gap(4, 6, "logs"),
            gap(7, 8, "logs"),
        ],
        12,
    )
    .unwrap();
    let a = db.window(h, &json!({"property":"events"}), 13).unwrap();
    assert_eq!(a["items"][0]["source"], "logs");
    assert_eq!(a["items"][1]["source"], "all");
    assert_eq!(a["items"][1]["from"], 3);
    assert_eq!(a["retentionLimited"], true);
    assert_eq!(
        db.window(h, &json!({}), 13).unwrap()["retentionLimited"],
        false
    );
    assert!(db.add_events(h, vec![gap(10, 9, "signals")], 12).is_err());
}
