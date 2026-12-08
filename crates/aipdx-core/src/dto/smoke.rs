//! Environment report of a debug build, read by the smoke test page.

use serde::Serialize;

/// What a debug build reports about its environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SmokeInfo {
    /// Version of the web engine; the WebKitGTK user agent does not carry it.
    pub webkit_version: String,
    /// Application identifier in effect after the debug identity rule.
    pub identifier: String,
    /// Directory where the application keeps its data.
    pub data_dir: String,
}

#[cfg(test)]
mod tests {
    use super::SmokeInfo;

    #[test]
    fn serializes_exactly_the_three_snake_case_fields() {
        let info = SmokeInfo {
            webkit_version: "2.52.6".to_owned(),
            identifier: "com.example.app.dev".to_owned(),
            data_dir: "/data/com.example.app.dev".to_owned(),
        };
        let value = serde_json::to_value(&info).expect("serializes");
        assert_eq!(
            value,
            serde_json::json!({
                "webkit_version": "2.52.6",
                "identifier": "com.example.app.dev",
                "data_dir": "/data/com.example.app.dev",
            })
        );
    }
}
