//! The public edition: this PC's model isn't shared with another machine, nor another's used here (src/model_share.rs).

use serde_json::Value;

pub fn pc_model(_: &Value) -> Option<(String, String, String)> {
    None
}
pub fn pc_sees(_: &Value) -> bool {
    false
}
