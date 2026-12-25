//! Computer control in this process, written in Zig (`src/desktop`). It starts
//! no other program, so a step costs about a millisecond.

use serde_json::{Value, json};
use std::sync::{Mutex, OnceLock};

unsafe extern "C" {
    fn vouy_desktop_call(req: *const u8, req_len: usize, out: *mut u8, out_cap: usize) -> usize;
}

/// The drivers keep state, so only one request runs at a time.
static OUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Sends one request. An answer that is not ok comes back as its error code
/// (`NotAllowed`, `NotFound`, `Refused`, …).
pub fn call(mut request: Value, action: &str) -> Result<Value, String> {
    if !request.is_object() {
        request = json!({});
    }
    request["action"] = json!(action);
    // An empty value means the same as none.
    if let Some(o) = request.as_object_mut() {
        o.retain(|_, v| !v.is_null());
    }
    let request = request.to_string();
    let mut out = OUT.lock().unwrap_or_else(|e| e.into_inner());
    out.resize(256 * 1024, 0);
    // SAFETY: both buffers outlive the call, and the lock makes it the only one.
    let n = unsafe { vouy_desktop_call(request.as_ptr(), request.len(), out.as_mut_ptr(), out.len()) };
    let answer: Value = serde_json::from_slice(&out[..n.min(out.len())]).map_err(|e| e.to_string())?;
    if answer["ok"] == true { Ok(answer) } else { Err(answer["code"].as_str().unwrap_or("Refused").to_string()) }
}

/// A place in pixels. The model also gives places as parts of the screen.
pub fn place(x: f64, y: f64) -> (f64, f64) {
    if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return (x, y);
    }
    static SCREEN: OnceLock<Mutex<Option<[f64; 4]>>> = OnceLock::new();
    let seen = call(json!({}), "screen").ok().and_then(|s| Some([s["x"].as_f64()?, s["y"].as_f64()?, s["w"].as_f64()?, s["h"].as_f64()?]));
    let mut last = SCREEN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    *last = seen.or(*last);
    let [left, top, w, h] = last.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    (left + x * w, top + y * h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_in_this_process() {
        assert_eq!(call(json!({}), "no such thing"), Err("Unsupported".into()));
        assert_eq!(call(json!({"url": "file:///etc/passwd"}), "open_url"), Err("BadRequest".into()));
        assert_eq!(place(640.0, 0.5), (640.0, 0.5));
    }
}
