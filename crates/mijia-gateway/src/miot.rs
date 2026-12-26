//! The public model client accepts one model URN. It cannot access hub
//! sessions, tool arguments, device names or device identifiers.
use std::{sync::Arc, time::Duration};

use mijia_service::{
    Error, Result,
    ports::{Models, Operation},
};
use reqwest::{Client, StatusCode, Url, redirect::Policy};
use serde_json::Value;

const SERVICE: &str = "https://miot-spec.org/miot-spec-v2/instance";
const MAX_DEFINITION: usize = 4 * 1024 * 1024;

pub struct Miot {
    client: Client,
}

fn definition_url(urn: &str) -> Result<Url> {
    if !urn.starts_with("urn:miot-spec-v2:device:")
        || urn.len() > 512
        || !urn
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
    {
        return Err(Error::Invalid("MIOT model URN"));
    }
    let mut url = Url::parse(SERVICE).map_err(|_| Error::Invalid("MIOT provider"))?;
    url.query_pairs_mut().append_pair("type", urn);
    Ok(url)
}

impl Miot {
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .https_only(true)
            .timeout(Duration::from_secs(10))
            .redirect(Policy::none())
            .build()
            .map_err(|_| Error::Unavailable("MIOT client"))?;
        Ok(Self { client })
    }
}

impl Models for Miot {
    fn definition(&self, urn: String) -> Operation<'_, Arc<Value>> {
        Box::pin(async move {
            let url = definition_url(&urn)?;
            let mut response = self.client.get(url).send().await.map_err(|error| {
                if error.is_timeout() {
                    Error::Timeout("MIOT provider")
                } else {
                    Error::Unavailable("MIOT provider")
                }
            })?;
            if response.status() == StatusCode::NOT_FOUND {
                return Err(Error::Unavailable("MIOT definition not found"));
            }
            if !response.status().is_success() {
                return Err(Error::Unavailable("MIOT definition"));
            }
            let mut data = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| Error::Unavailable("MIOT definition"))?
            {
                if chunk.len() > MAX_DEFINITION - data.len() {
                    return Err(Error::Protocol("oversized MIOT definition"));
                }
                data.extend_from_slice(&chunk);
            }
            let value: Value =
                serde_json::from_slice(&data).map_err(|_| Error::Protocol("MIOT definition"))?;
            if value.get("type").is_some_and(|kind| kind != &urn) {
                return Err(Error::Protocol("MIOT model mismatch"));
            }
            if value["services"].as_array().is_none_or(Vec::is_empty) {
                return Err(Error::Protocol("missing services"));
            }
            Ok(Arc::new(value))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_sees_only_the_complete_model_identifier() {
        let model = "urn:miot-spec-v2:device:light:0000A001:fixture:1";
        let url = definition_url(model).unwrap();
        assert_eq!(url.host_str(), Some("miot-spec.org"));
        assert!(url.query_pairs().eq([("type".into(), model.into())]));
        for invalid in [
            "demo",
            "urn:miot-spec-v2:device:test?extra",
            "urn:miot-spec-v2:device:a&b",
        ] {
            assert!(definition_url(invalid).is_err());
        }
    }
}
