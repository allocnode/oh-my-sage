use serde_json::Value;

// 英文候选只匹配规范短名，不能按子串把目标温度和当前温度混为一谈。
// 开关、动作及事件按所在能力表分开查找。
const NAMES: &[&[&str]] = &[
    &["on", "switch", "开关", "电源开关", "电源", "通电"],
    &["brightness", "亮度", "明暗"],
    &["color-temperature", "color-temp", "色温", "冷暖"],
    &["color", "颜色"],
    &["rgb", "RGB颜色"],
    &["color-mode", "色彩模式"],
    &["night-light", "夜灯"],
    &["mode", "模式", "工作模式"],
    &["fan-level", "风速", "风档", "风速档位", "档位"],
    &["speed-level", "速度档位"],
    &["motor-control", "电机控制"],
    &["target-position", "目标位置"],
    &["current-position", "当前位置"],
    &["horizontal-swing", "水平摆风", "左右摆风"],
    &["vertical-swing", "垂直摆风", "上下摆风"],
    &["target-temperature", "目标温度", "设定温度"],
    &[
        "temperature",
        "environment-temperature",
        "current-temperature",
        "温度",
        "当前温度",
        "室温",
    ],
    &["relative-humidity", "humidity", "湿度", "相对湿度"],
    &["target-humidity", "目标湿度", "设定湿度"],
    &["volume", "音量", "声音大小"],
    &["mute", "静音"],
    &["illumination", "illuminance", "光照度", "照度"],
    &["battery-level", "电池电量", "剩余电量", "电量", "电池剩余"],
    &["electric-power", "功率", "实时功率"],
    &["power-consumption", "耗电量"],
    &["pm2.5-density", "pm25-density", "PM2.5", "PM2.5浓度"],
    &["co2-density", "二氧化碳浓度", "CO2浓度"],
    &["air-quality", "空气质量"],
    &["motion-state", "移动状态"],
    &["illumination-degree", "光照等级"],
    &["switch-status", "开关状态"],
    &["has-someone-duration", "有人时长"],
    &["no-one-duration", "无人时长"],
    &["no-one-determine-time", "无人判定时间"],
    &["contact-state", "接触状态"],
    &["no-motion-duration", "无人移动时长"],
    &["occupancy-status", "有人状态", "人体存在", "有人"],
    &["charging-state", "充电状态"],
    &["status", "状态"],
    &["fault", "故障"],
    &["text", "文本", "文字"],
    &["play-text", "播放文本", "播报", "文字播报"],
    &["play", "播放"],
    &["pause", "暂停"],
    &["stop", "停止"],
    &["start-sweep", "开始清扫"],
    &["stop-sweeping", "停止清扫"],
    &["start-charge", "开始充电", "回充"],
    &["click", "single-click", "单击"],
    &["double-click", "双击"],
    &["triple-click", "三击"],
    &["long-press", "长按"],
    &["motion-detected", "检测到移动", "有人移动"],
    &["door-opened", "开门"],
    &["door-closed", "关门"],
];

fn normalized(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace(['_', ' '], "-")
}

fn same_name(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && normalized(a) == normalized(b)
}

fn short_name(item: &Value) -> Option<&str> {
    item["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let urn = item["propertyUrn"].as_str()?;
            urn.strip_prefix("urn:miot-spec-v2:property:")?
                .split(':')
                .next()
        })
}

// 不把当前设备的 display 文案当作新能力。英文短名、别名和中文名都做完整匹配。
fn synonyms(item: &Value, name: &str) -> &'static [&'static str] {
    let key = normalized(name);
    if item["dtype"] == "bool" && matches!(key.as_str(), "on" | "switch" | "power") {
        return &["开关", "电源开关", "电源", "通电", "on", "switch", "power"];
    }
    NAMES
        .iter()
        .copied()
        .find(|g| g.iter().any(|s| s.eq_ignore_ascii_case(&key)))
        .unwrap_or_default()
}

/// 可展示的名称按中文、规范短名和其他同义词排序，保留规范短名原始拼写。
pub fn capability_aliases(item: &Value) -> Vec<String> {
    let Some(name) = short_name(item)
        .or_else(|| item["desc"].as_str())
        .filter(|s| !s.trim().is_empty())
    else {
        return Vec::new();
    };
    let mut names = vec![name.to_owned()];
    names.extend(
        synonyms(item, name)
            .iter()
            .filter(|s| **s != name)
            .map(|s| (*s).to_owned()),
    );
    names.sort_by_key(|n| n.is_ascii());
    names
}

/// 按当前设备的服务、能力名称或数字地址匹配。调用者需要保留全部匹配项以便消歧。
pub fn capability_matches(item: &Value, token: &str) -> bool {
    let token = token.trim();
    if token.is_empty() {
        return false;
    }
    for (id, sep) in [("piid", "/"), ("aiid", ".a"), ("eiid", ".e")] {
        if let Some((service, field)) = token.split_once(sep)
            && let (Ok(siid), Ok(iid)) = (service.parse::<u64>(), field.parse::<u64>())
        {
            return item["siid"].as_u64() == Some(siid) && item[id].as_u64() == Some(iid);
        }
    }
    let field = if let Some((service, field)) = token.split_once('/') {
        if !item["serviceName"]
            .as_str()
            .is_some_and(|s| same_name(s, service))
            && !item["siid"]
                .as_u64()
                .is_some_and(|s| s.to_string() == service)
        {
            return false;
        }
        field
    } else {
        token
    };
    if item["desc"].as_str().is_some_and(|s| same_name(s, field)) {
        return true;
    }
    let Some(name) = short_name(item).or_else(|| item["desc"].as_str()) else {
        return false;
    };
    let key = normalized(field);
    normalized(name) == key
        || synonyms(item, name)
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&key))
}
