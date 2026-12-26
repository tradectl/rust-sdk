//! The `ml` block of a strategy entry: an order-size multiplier from a model file.
//!
//! ```json
//! "ml": { "enabled": true, "mode": "shadow", "model": "shot-short-v1.txt",
//!         "sizeLow": 0.5, "sizeHigh": 1.5, "maxOrderUsd": 0 }
//! ```
//!
//! It lives in the entry's flattened params (like `pairSelector`), so it round-trips through
//! every config path and never reaches the plugin, which only sees numbers.

use serde::{Deserialize, Serialize};

/// The key of the block inside a strategy entry.
pub const ML_KEY: &str = "ml";

/// What the multiplier does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MlMode {
    /// Score every fill and record the size the model would have used; orders are not changed.
    #[default]
    #[serde(alias = "Shadow", alias = "SHADOW")]
    Shadow,
    /// Multiply each entry order's size by the model's multiplier.
    #[serde(alias = "On", alias = "ON")]
    On,
}

impl MlMode {
    pub fn as_str(self) -> &'static str {
        match self {
            MlMode::Shadow => "shadow",
            MlMode::On => "on",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MlConfig {
    /// Off by default: the block can stay in the config switched off.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub mode: MlMode,
    /// Model file: a name in `~/.tradectl/ml/`, or a path.
    #[serde(default)]
    pub model: String,
    /// Multiplier for the lowest 30% of scores. Default: the model's (0.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_low: Option<f64>,
    /// Multiplier for the highest 30% of scores. Default: the model's (1.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_high: Option<f64>,
    /// Largest entry order in USD after the multiplier (`on` mode). 0 or absent: no cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_order_usd: Option<f64>,
}

/// Bounds the bot accepts, so a typo cannot turn into a 50× order.
pub const ML_SIZE_LOW_MIN: f64 = 0.1;
pub const ML_SIZE_HIGH_MAX: f64 = 3.0;

/// `/…`, `~/…`, a Windows drive (`C:\…`, `C:/…`) or a UNC path (`\\host\…`).
fn full_path(m: &str) -> bool {
    let b = m.as_bytes();
    let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\');
    m.starts_with('/') || m.starts_with("~/") || m.starts_with("\\\\") || drive
}

impl MlConfig {
    /// Every rule a saved block must pass; the messages name the key.
    pub fn problems(&self) -> Vec<String> {
        let mut out = vec![];
        if self.enabled && self.model.trim().is_empty() {
            out.push("ml.model is required when ml.enabled is true".to_string());
        }
        // A relative path would be read against the bot's run dir by the bot
        // and against the cwd by the CLI: only a bare name or a full path.
        // Decided by the text, not by this computer's OS: a Lab on Windows
        // checks a path the bot reads on Linux.
        let m = self.model.trim();
        let pathy = m.contains('/') || m.contains('\\');
        if (pathy && !full_path(m)) || matches!(m, "~" | "." | "..") {
            out.push(format!(
                "ml.model {m:?} must be a file name (read from ~/.tradectl/ml/) or a full path (/…, ~/… or C:\\…)"
            ));
        }
        if let Some(v) = self.size_low {
            if !(v.is_finite() && (ML_SIZE_LOW_MIN..=1.0).contains(&v)) {
                out.push(format!("ml.sizeLow {v} must be from {ML_SIZE_LOW_MIN} to 1"));
            }
        }
        if let Some(v) = self.size_high {
            if !(v.is_finite() && (1.0..=ML_SIZE_HIGH_MAX).contains(&v)) {
                out.push(format!("ml.sizeHigh {v} must be from 1 to {ML_SIZE_HIGH_MAX}"));
            }
        }
        if let Some(v) = self.max_order_usd {
            if !(v.is_finite() && v >= 0.0) {
                out.push(format!("ml.maxOrderUsd {v} must be 0 (no cap) or more"));
            }
        }
        out
    }

    /// [`MlConfig::problems`] plus the rule of the computer that reads the
    /// file (the bot, the CLI): a path must be a full path HERE. `problems()`
    /// decides by the text, for a Lab on another OS; a `C:\…` path passes it
    /// and is a relative name on a Linux bot, and `/…` is drive-relative on
    /// a Windows one.
    pub fn problems_here(&self) -> Vec<String> {
        let mut out = self.problems();
        let m = self.model.trim();
        let pathy = m.contains('/') || m.contains('\\') || m.contains(':');
        let flagged = out.iter().any(|p| p.starts_with("ml.model"));
        if self.enabled && !m.is_empty() && pathy && !flagged && !ml_model_path(m).is_absolute() {
            out.push(format!(
                "ml.model {m:?} is not a full path on this computer ({}): use a file name in ~/.tradectl/ml/ or a full path",
                std::env::consts::OS
            ));
        }
        out
    }

    /// The cap in USD, if set.
    pub fn cap_usd(&self) -> Option<f64> {
        self.max_order_usd.filter(|v| *v > 0.0)
    }
}

/// Where model files live by default: `~/.tradectl/ml/`.
pub fn ml_dir() -> std::path::PathBuf {
    crate::paths::tradectl_dir().join("ml")
}

/// The file `model` names: a bare file name is looked up in [`ml_dir`]; a path
/// (with a `/` or a `\`) is taken as it is, and `~/` at the start is the home.
pub fn ml_model_path(model: &str) -> std::path::PathBuf {
    let m = model.trim();
    if let Some(rest) = m.strip_prefix("~/") {
        return dirs::home_dir().unwrap_or_default().join(rest);
    }
    if m.contains('/') || m.contains('\\') {
        return std::path::PathBuf::from(m);
    }
    ml_dir().join(m)
}

/// Parse the `ml` block of an entry's params. `Ok(None)` when there is none.
pub fn ml_from_params(
    params: &std::collections::HashMap<String, serde_json::Value>,
) -> Result<Option<MlConfig>, String> {
    let Some(v) = params.get(ML_KEY) else { return Ok(None) };
    if v.is_null() {
        return Ok(None);
    }
    let cfg: MlConfig = serde_json::from_value(v.clone()).map_err(|e| format!("ml: {e}"))?;
    Ok(Some(cfg))
}

/// The keys an `ml` block reads.
pub const ML_KEYS: [&str; 6] = ["enabled", "mode", "model", "sizeLow", "sizeHigh", "maxOrderUsd"];

/// Keys of an `ml` block the sizer does not read: serde drops them, so a
/// typo like `maxOrderUSD` silently does nothing.
pub fn ml_unknown_keys(block: &serde_json::Value) -> Vec<String> {
    block
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
        .filter(|k| !ML_KEYS.contains(&k.as_str()))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    /// Only a bare name or a full path: a relative one means two files.
    #[test]
    fn a_relative_model_path_is_a_problem() {
        let p = |m: &str| super::MlConfig { enabled: true, model: m.into(), ..Default::default() }.problems();
        // The same answer on every OS (the Lab may run on Windows).
        for ok in ["m.txt", "/srv/models/m.txt", "~/models/m.txt", "C:\\models\\m.txt", "D:/m.txt", "\\\\nas\\m.txt"] {
            assert!(p(ok).is_empty(), "{ok}: {:?}", p(ok));
        }
        for bad in ["models/m.txt", "./m.txt", "../m.txt", "~", "models\\m.txt", "~\\m.txt"] {
            assert!(p(bad).iter().any(|e| e.starts_with("ml.model")), "{bad}: {:?}", p(bad));
        }
    }

    /// The bot and the CLI check a path on their own OS too: a Windows path
    /// passes the Lab's rule and is no full path on a Unix bot.
    #[test]
    fn a_path_that_is_not_full_here_is_a_problem_here() {
        let c = |m: &str| super::MlConfig { enabled: true, model: m.into(), ..Default::default() };
        assert!(c("C:\\m\\x.txt").problems().is_empty());
        let here = |m: &str| c(m).problems_here();
        if cfg!(unix) {
            assert!(here("C:\\m\\x.txt").iter().any(|p| p.contains("not a full path on this computer")), "{:?}", here("C:\\m\\x.txt"));
            assert!(here("D:/x.txt").iter().any(|p| p.contains("not a full path")));
            for ok in ["m.txt", "/srv/m.txt", "~/m.txt", "C:x.txt"] {
                assert!(here(ok).is_empty(), "{ok}: {:?}", here(ok));
            }
        }
        // One line per bad path, not two; a switched-off block reads no file.
        assert_eq!(here("models/m.txt").len(), 1);
        assert!(super::MlConfig { enabled: false, model: "C:\\x".into(), ..Default::default() }.problems_here().is_empty());
    }

    /// The key list follows the struct: every field, nothing more.
    #[test]
    fn the_key_list_is_the_structs() {
        let full = super::MlConfig { size_low: Some(0.5), size_high: Some(1.5), max_order_usd: Some(1.0), ..Default::default() };
        let v = serde_json::to_value(full).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        let mut want = super::ML_KEYS.to_vec();
        keys.sort();
        want.sort();
        assert_eq!(keys, want);
        let typo = serde_json::json!({"enabled": true, "maxOrderUSD": 5, "sizehigh": 1.2});
        assert_eq!(super::ml_unknown_keys(&typo), vec!["maxOrderUSD".to_string(), "sizehigh".to_string()]);
    }

    use super::*;

    fn parse(v: serde_json::Value) -> Result<Option<MlConfig>, String> {
        let mut p = std::collections::HashMap::new();
        p.insert("ml".to_string(), v);
        ml_from_params(&p)
    }

    #[test]
    fn defaults_are_off_and_shadow() {
        let c = parse(serde_json::json!({})).unwrap().unwrap();
        assert!(!c.enabled);
        assert_eq!(c.mode, MlMode::Shadow);
        assert!(c.problems().is_empty());
    }

    #[test]
    fn the_mode_word_takes_any_usual_case() {
        for w in ["on", "On", "ON"] {
            assert_eq!(parse(serde_json::json!({ "mode": w })).unwrap().unwrap().mode, MlMode::On, "{w}");
        }
        assert_eq!(parse(serde_json::json!({ "mode": "Shadow" })).unwrap().unwrap().mode, MlMode::Shadow);
    }

    #[test]
    fn a_bad_mode_word_is_refused() {
        let e = parse(serde_json::json!({ "mode": "live" })).unwrap_err();
        assert!(e.contains("ml:"), "{e}");
    }

    #[test]
    fn out_of_range_values_are_named() {
        let c = parse(serde_json::json!({ "enabled": true, "sizeLow": 0.0, "sizeHigh": 10, "maxOrderUsd": -1 }))
            .unwrap()
            .unwrap();
        let p = c.problems();
        assert_eq!(p.len(), 4, "{p:?}");
        assert!(p.iter().any(|x| x.contains("ml.model")));
        assert!(p.iter().any(|x| x.contains("ml.sizeLow")));
        assert!(p.iter().any(|x| x.contains("ml.sizeHigh")));
        assert!(p.iter().any(|x| x.contains("ml.maxOrderUsd")));
    }

    #[test]
    fn round_trips_without_unset_keys() {
        let c = parse(serde_json::json!({ "enabled": true, "mode": "on", "model": "m.txt" })).unwrap().unwrap();
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v, serde_json::json!({ "enabled": true, "mode": "on", "model": "m.txt" }));
    }
    #[test]
    fn model_names_resolve_under_the_ml_dir() {
        assert!(ml_model_path("shot.txt").ends_with(".tradectl/ml/shot.txt"));
        assert_eq!(ml_model_path("/srv/m.txt"), std::path::PathBuf::from("/srv/m.txt"));
        assert!(ml_model_path("~/m.txt").ends_with("m.txt"));
        assert!(!ml_model_path("~/m.txt").to_string_lossy().contains('~'));
    }
}
