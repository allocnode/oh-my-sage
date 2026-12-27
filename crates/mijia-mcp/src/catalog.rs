use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use jsonschema::Validator;
use mijia_rules::language::{self, Language};
use rmcp::{ErrorData, model::Tool};
use serde_json::Value;

pub(crate) struct Contract {
    pub definition: Tool,
    pub input: Validator,
    pub output: Validator,
    pub write: bool,
}

impl Contract {
    /// A tool may support both previews and writes. Use the same decision for
    /// client timeouts and server receipts after validating the arguments.
    pub fn mutating(&self, args: &Value) -> bool {
        match self.definition.name.as_ref() {
            "mijia_climate"
            | "mijia_control"
            | "mijia_calibrate_camera"
            | "mijia_camera_ptz"
            | "mijia_camera_presets" => args["execute"] == true,
            "mijia_device_preferences" => args["action"].as_str().is_some_and(|a| a != "list"),
            _ => self.write && args["dryRun"] != true,
        }
    }
}

struct Catalog {
    entries: HashMap<String, Contract>,
    tools: Arc<[Tool]>,
}

// Only schema descriptions and tool labels are translatable. Preserve enum values,
// IDs, patterns and every other field byte-for-byte in the original contract.
fn translate_fields(schema: &mut Value, fields: &Value) {
    match schema {
        Value::Object(object) => {
            for (key, value) in object {
                if key == "description"
                    && let Some(text) = value.as_str()
                    && let Some(label) = fields.get(text)
                {
                    *value = label.clone();
                } else {
                    translate_fields(value, fields);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                translate_fields(item, fields);
            }
        }
        _ => {}
    }
}

fn definitions(language: Language, raw: &str, english: &str) -> Result<Vec<Value>, ErrorData> {
    let broken = || ErrorData::internal_error("Invalid embedded tool schemas", None);
    let mut catalog: Value = serde_json::from_str(raw).map_err(|_| broken())?;
    let Value::Array(mut tools) = catalog["tools"].take() else {
        return Err(broken());
    };
    if language == Language::English {
        let dictionary: Value = serde_json::from_str(english).map_err(|_| broken())?;
        for tool in &mut tools {
            let name = tool["name"].as_str().ok_or_else(broken)?;
            let labels = dictionary["tools"].get(name).ok_or_else(broken)?;
            for key in ["title", "description"] {
                tool[key] = labels
                    .get(key)
                    .filter(|v| v.is_string())
                    .ok_or_else(broken)?
                    .clone();
            }
            for key in ["inputSchema", "outputSchema"] {
                translate_fields(&mut tool[key], &dictionary["fields"]);
            }
        }
    }
    Ok(tools)
}

fn compile(language: Language) -> Result<Catalog, ErrorData> {
    let broken = || ErrorData::internal_error("Invalid embedded tool schemas", None);
    // Keep the original contract intact for TypeScript and Web consumers.
    let shared = definitions(
        language,
        include_str!("../../../tests/fixtures/mcp/catalog.json"),
        include_str!("../../../src/i18n/mcp-catalog.json"),
    )?;
    let native = definitions(
        language,
        include_str!("../../../tests/fixtures/mcp/native-catalog.json"),
        include_str!("../../../src/i18n/mcp-catalog-native.json"),
    )?;
    if shared.len() != 32 || native.len() != 15 {
        return Err(broken());
    }
    let mut entries = HashMap::new();
    let mut tools = Vec::new();
    for def in shared.into_iter().chain(native) {
        let definition: Tool = serde_json::from_value(def.clone()).map_err(|_| broken())?;
        // Preserve the reviewed order across processes and transports.
        tools.push(definition.clone());
        let input = jsonschema::options()
            .should_validate_formats(false)
            .build(&def["inputSchema"])
            .map_err(|_| broken())?;
        let output = jsonschema::validator_for(&def["outputSchema"]).map_err(|_| broken())?;
        let write = def["annotations"]["readOnlyHint"] == false;
        if entries
            .insert(
                definition.name.to_string(),
                Contract {
                    definition,
                    input,
                    output,
                    write,
                },
            )
            .is_some()
        {
            return Err(broken());
        }
    }
    Ok(Catalog {
        entries,
        tools: tools.into(),
    })
}

fn catalog() -> Result<&'static Catalog, ErrorData> {
    static DEFINITIONS: OnceLock<Result<Catalog, ErrorData>> = OnceLock::new();
    DEFINITIONS
        .get_or_init(|| compile(language::current()))
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn contract(name: &str) -> Result<&'static Contract, ErrorData> {
    catalog()?
        .entries
        .get(name)
        .ok_or_else(|| ErrorData::invalid_params("Unknown tool", None))
}

pub(crate) fn tools() -> Result<Arc<[Tool]>, ErrorData> {
    Ok(catalog()?.tools.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn english_contract_covers_all_tools_and_arguments() {
        let en = compile(Language::English).unwrap();
        let zh = compile(Language::Chinese).unwrap();
        assert_eq!(en.tools.len(), 47);
        for (item, original) in en.tools.iter().zip(zh.tools.iter()) {
            assert_eq!(item.name, original.name);
            let serialized = serde_json::to_string(item).unwrap();
            assert!(
                !serialized.chars().any(|ch| ('一'..='鿿').contains(&ch)),
                "incomplete translation for {}",
                item.name
            );
            assert_ne!(item.description, original.description);
            assert_eq!(item.annotations, original.annotations);
        }
    }

    #[test]
    fn native_previews_and_private_routes_stay_distinct() {
        let c = compile(Language::English).unwrap();
        let prefs = &c.entries["mijia_device_preferences"];
        assert!(!prefs.mutating(&serde_json::json!({})));
        assert!(!prefs.mutating(&serde_json::json!({"action":"list"})));
        assert!(prefs.mutating(&serde_json::json!({"action":"delete_group","name":"demo"})));
        for name in [
            "mijia_control",
            "mijia_climate",
            "mijia_camera_ptz",
            "mijia_camera_presets",
            "mijia_calibrate_camera",
        ] {
            let tool = &c.entries[name];
            assert!(tool.write);
            assert!(!tool.mutating(&serde_json::json!({})));
            assert!(tool.mutating(&serde_json::json!({"execute":true})));
        }
        for name in [
            "mijia_get_properties",
            "mijia_snapshot",
            "mijia_health_check",
            "mijia_trace",
        ] {
            assert!(
                !c.entries[name]
                    .input
                    .is_valid(&serde_json::json!({"allowHa":true}))
            );
        }
        for op in ["activity", "alignment"] {
            assert!(
                !c.entries["mijia_camera_ptz"]
                    .input
                    .is_valid(&serde_json::json!({"did":"1","op":op}))
            );
        }
        let control = &c.entries["mijia_control"];
        let mut request = serde_json::json!({"items":[{"device":"demo","property":"2/1","value":true}],"scene":"demo"});
        assert!(control.input.is_valid(&request));
        for excluded in ["bridge", "automation"] {
            request[excluded] = serde_json::json!({});
            assert!(!control.input.is_valid(&request));
            request.as_object_mut().unwrap().remove(excluded);
        }
    }
}
