use super::{matches, valid_path, ApiError, ApiResult};
use serde_json::{json, Value};

pub fn encode(value: &str) -> String {
    value
        .as_bytes()
        .iter()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(b) {
                (*b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub fn validate(value: Value) -> ApiResult<Value> {
    if !value.is_object()
        || (!valid_path(&value["path"])
            && !value["locator"].is_object()
            && !value["saved"].is_object())
    {
        return Err(ApiError::new(
            400,
            "Выберите актуальную модель или выражение",
        ));
    }
    if let Some(saved) = value.get("saved") {
        typeql_protocol::protocol::SavedAddress::parse(saved)
            .map_err(|message| ApiError::new(400, message))?;
        if value.as_object().is_some_and(|fields| {
            fields
                .keys()
                .any(|key| key != "saved" && key != "generation")
        }) {
            return Err(ApiError::new(400, "Неоднозначная ссылка"));
        }
    }
    if let Some(locator) = value.get("locator") {
        if !locator.is_object()
            || locator["uri"]
                .as_str()
                .is_none_or(|v| !v.starts_with("file://") || !v.ends_with(".lua"))
            || locator["anchor"]
                .as_str()
                .is_none_or(|v| !matches(r"^[a-f0-9]{16}$", v))
            || super::integer(&locator["position"]["line"]).is_none()
            || super::integer(&locator["position"]["character"]).is_none()
        {
            return Err(ApiError::new(400, "Некорректная ссылка на выражение"));
        }
    }
    for (key, regex, message) in [
        ("reference", r"^dimension\d+$", "Некорректная ссылка на тип"),
        ("member", r"^[A-Za-z_]\w*$", "Некорректная метрика"),
        (
            "component",
            r"^[1-9]\d*(\.[1-9]\d*)*$",
            "Некорректный компонент множества",
        ),
    ] {
        if let Some(v) = value[key].as_str().filter(|v| !v.is_empty()) {
            if !matches(regex, v) {
                return Err(ApiError::new(400, message));
            }
        }
    }
    if value["dimension"]
        .as_str()
        .is_some_and(|v| !v.is_empty() && !["result", "domain"].contains(&v))
    {
        return Err(ApiError::new(400, "Некорректная размерность"));
    }
    Ok(value)
}

pub fn object(selector: &Value) -> ApiResult<String> {
    let mut base = if let Some(saved) = selector.get("saved") {
        typeql_protocol::protocol::SavedAddress::parse(saved)
            .map_err(|message| ApiError::new(400, message))?
            .url()
    } else if let Some(path) = selector["path"].as_str().filter(|s| !s.is_empty()) {
        format!("/m/{}", encode(path))
    } else {
        let bytes = serde_json::to_vec(&selector["locator"]).map_err(ApiError::internal)?;
        format!(
            "/e/{}",
            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
        )
    };
    let mut query = Vec::new();
    if let Some(args) = selector.get("arguments").filter(|v| !v.is_null()) {
        query.push(format!("arguments={}", encode(&args.to_string())));
    }
    for (field, parameter) in [
        ("reference", "ref"),
        ("member", "metric"),
        ("dimension", "dimension"),
        ("component", "component"),
        ("generation", "generation"),
    ] {
        if let Some(value) = selector[field].as_str().filter(|v| !v.is_empty()) {
            query.push(format!("{parameter}={}", encode(value)));
        }
    }
    if !query.is_empty() {
        base.push('?');
        base.push_str(&query.join("&"));
    }
    Ok(base)
}

pub fn saved(selector: &Value) -> ApiResult<typeql_protocol::protocol::SavedAddress> {
    if let Some(saved) = selector.get("saved") {
        return typeql_protocol::protocol::SavedAddress::parse(saved)
            .map_err(|error| ApiError::new(400, error));
    }
    let error = if selector.get("locator").is_some() {
        crate::requests::EXPLORER_LOCATOR
    } else {
        crate::requests::EXPLORER_NEEDS_SAVED
    };
    Err(ApiError::new(422, error))
}

/// Attach the shared revision to derived links.
pub fn decorate(mut value: Value) -> Value {
    let version = value["version"].as_str().map(str::to_owned);
    if let (Some(version), Some(document)) = (
        &version,
        value.get_mut("document").and_then(Value::as_object_mut),
    ) {
        document.insert("generation".into(), json!(version));
    }
    fn visit(value: &mut Value, version: Option<&str>) {
        match value {
            Value::Object(fields) => {
                for (key, item) in fields {
                    if key == "url" {
                        if let Some(url) = item
                            .as_str()
                            .filter(|v| v.starts_with("/m/") || v.starts_with("/e/"))
                        {
                            let mut url = url.to_owned();
                            let mut extra = Vec::new();
                            if !url.contains("generation=")
                                && (url.contains("ref=")
                                    || url.contains("component=")
                                    || url.contains("dimension="))
                            {
                                if let Some(version) = version {
                                    extra.push(format!("generation={}", encode(version)));
                                }
                            }
                            if !extra.is_empty() {
                                url.push(if url.contains('?') { '&' } else { '?' });
                                url.push_str(&extra.join("&"));
                            }
                            *item = json!(url);
                        }
                    } else {
                        visit(item, version);
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    visit(item, version);
                }
            }
            _ => (),
        }
    }
    visit(&mut value, version.as_deref());
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_metric_domains_survive_browser_addresses() {
        let urls = ["left", "right"].map(|domain| {
            let saved =
                json!({"cell":"ab".repeat(32),"namespace":"sample","name":"score","domain":domain});
            let selector = json!({"saved":saved});
            let url = object(&selector).unwrap();
            let bytes = url[3..]
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), saved);
            url
        });
        assert_ne!(urls[0], urls[1]);
    }
    #[test]
    fn arguments_and_derived_generation_survive_saved_urls() {
        let selector = json!({"path":"base.Model","arguments":{"fields":["id"]},"reference":"dimension1","generation":"current"});
        let url = object(&selector).unwrap();
        assert!(
            url.contains("ref=dimension1")
                && url.contains("generation=current")
                && url.contains("arguments=")
        );
        let result = decorate(
            json!({"version":"next","document":{},"nodes":[{"url":"/m/base.Model?ref=dimension1"}]}),
        );
        assert_eq!(result["document"]["generation"], "next");
        assert_eq!(
            result["nodes"][0]["url"],
            "/m/base.Model?ref=dimension1&generation=next"
        );
    }
}
