//! The public edition (built without the `lumi` feature): there is no link to a companion server, so everything that
//! asks about one hears "no". The real thing is src/lumi_link/, compiled only into the Pi's and the personal edition.

use serde_json::Value;

pub fn enabled() -> bool {
    false
}
pub fn is_linked(_: &Value) -> bool {
    false
}
pub fn context(_: &Value, _: &str, _: &str) -> Result<(String, String), String> {
    Err(String::new())
}
pub fn did_from(_: &[String]) -> Vec<String> {
    vec![]
}
pub fn said(_: &Value, _: &str, _: &str, _: &[String], _: Option<&str>) {}
pub fn mcp_server(_: &Value) -> Option<crate::mcp::ServerCfg> {
    None
}
pub fn status(_: &Value) -> Value {
    Value::Null
}
pub mod host {
    pub fn paused() -> bool {
        false
    }
    pub fn hold_if_lent(_: &crate::turns::Turn) -> Result<(), String> {
        Ok(())
    }
}
