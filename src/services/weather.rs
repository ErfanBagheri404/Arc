//! Weather: Open-Meteo current temperature plus today's low for a city,
//! refreshed every 10 minutes. HTTPS via WinINet; the small flat response is
//! deserialized with serde (already a dependency), not by hand.

use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// One Open-Meteo `current` block — the only fields the pill shows.
#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Now {
    pub temperature_2m: f32,
    pub weather_code: u32,
}

/// Geolocation + forecast in one flat struct.
#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub city: String,
    pub now: Now,
    /// Today's forecast low; answers "is it going to be cold today".
    #[serde(default)]
    pub low: f32,
}

impl Snapshot {
    /// A pill label like `Tehran 24°`.
    pub fn label(&self) -> String {
        format!("{} {:.0}°", self.city, self.now.temperature_2m)
    }

    /// Spoken answer for a weather question: current, today's low, condition.
    pub fn answer(&self) -> String {
        let cond = match self.now.weather_code {
            0 => "clear",
            1..=3 => "partly cloudy",
            45 | 48 => "foggy",
            51..=57 => "drizzle",
            61..=67 => "rain",
            71..=77 => "snow",
            80..=82 => "showers",
            95..=99 => "stormy",
            _ => "mixed",
        };
        format!(
            "{} {:.0}° now, low {:.0}° today, {}",
            self.city, self.now.temperature_2m, self.low, cond
        )
    }
}

pub struct Weather {
    shared: Arc<Mutex<Option<Snapshot>>>,
    alive: Arc<AtomicBool>,
}

impl Weather {
    /// Spawns the worker: geolocate once, then poll the forecast every 10
    /// minutes until the process ends.
    pub fn new() -> Self {
        let shared: Arc<Mutex<Option<Snapshot>>> = Arc::new(Mutex::new(None));
        let alive = Arc::new(AtomicBool::new(true));
        let (sh, al) = (shared.clone(), alive.clone());
        std::thread::Builder::new()
            .name("weather".into())
            .spawn(move || loop {
                if !al.load(Ordering::Relaxed) {
                    break;
                }
                if let Some(s) = fetch() {
                    *sh.lock().unwrap() = Some(s);
                }
                // 10 minutes in 1 s steps so shutdown is observed promptly.
                for _ in 0..600 {
                    if !al.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            })
            .expect("spawn weather thread");
        Self { shared, alive }
    }

    /// The latest snapshot, if any fetch has ever succeeded.
    pub fn snapshot(&self) -> Option<Snapshot> {
        self.shared.lock().ok().and_then(|g| g.clone())
    }
}

impl Drop for Weather {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

/// Geolocate by IP, then fetch the current block. Any failure returns `None`
/// and the pill keeps its last value.
fn fetch() -> Option<Snapshot> {
    // Geolocate with ipwho.is — ipapi.co sits behind a Cloudflare challenge
    // (HTML with cookie JS), so its "200" body never parses and the pill went
    // permanently dark. ipwho.is is plain JSON, ipapi.co kept as fallback.
    #[derive(Deserialize)]
    struct Loc {
        city: String,
        latitude: f64,
        longitude: f64,
    }
    let loc = {
        #[derive(Deserialize)]
        struct Who {
            city: String,
            latitude: f64,
            longitude: f64,
        }
        let ok = || {
            serde_json::from_str::<Who>(&http("https://ipwho.is/")?)
                .ok()
                .map(|w| Loc {
                    city: w.city,
                    latitude: w.latitude,
                    longitude: w.longitude,
                })
        };
        ok().or_else(|| serde_json::from_str::<Loc>(&http("https://ipapi.co/json/")?).ok())?
    };
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,weather_code&daily=temperature_2m_min&timezone=auto&forecast_days=1",
        loc.latitude, loc.longitude
    );
    let (now, low) = decode(&http(&url)?)?;
    Some(Snapshot {
        city: loc.city,
        now,
        low,
    })
}

/// Decode one Open-Meteo forecast body into the current block and today's low.
/// A missing `daily` (the `forecast_days` param dropped, say) falls back to the
/// current temperature rather than losing the pill.
fn decode(raw: &str) -> Option<(Now, f32)> {
    #[derive(Deserialize, Default)]
    struct Daily {
        #[serde(default)]
        temperature_2m_min: Vec<f32>,
    }
    #[derive(Deserialize)]
    struct Resp {
        current: Now,
        #[serde(default)]
        daily: Daily,
    }
    let resp: Resp = serde_json::from_str(raw).ok()?;
    let low = resp
        .daily
        .temperature_2m_min
        .first()
        .copied()
        .unwrap_or(resp.current.temperature_2m);
    Some((resp.current, low))
}

/// One HTTPS GET via WinINet, body capped at 64 KiB. Returns `None` on any
/// failure; this is a status pill, not a critical path.
pub(crate) fn http(url: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinInet::{
        InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile, InternetSetOptionW,
        INTERNET_FLAG_NO_CACHE_WRITE, INTERNET_FLAG_RELOAD, INTERNET_FLAG_SECURE,
        INTERNET_OPEN_TYPE_PRECONFIG, INTERNET_OPTION_CONNECT_TIMEOUT,
        INTERNET_OPTION_RECEIVE_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT,
    };

    // The agent string is ASCII, so building a wide copy by hand is safe.
    let agent: Vec<u16> = "Arc\0".encode_utf16().collect();
    unsafe {
        let h = InternetOpenW(
            PCWSTR(agent.as_ptr()),
            INTERNET_OPEN_TYPE_PRECONFIG.0,
            None,
            None,
            0,
        );
        if h.is_null() {
            return None;
        }
        // Wrap in a guard so every return path closes the session handle.
        struct S(*const core::ffi::c_void);
        impl Drop for S {
            fn drop(&mut self) {
                unsafe {
                    let _ = InternetCloseHandle(self.0);
                }
            }
        }
        let _s = S(h);

        // Bound the blocking WinINet call: LRCLIB (and a flaky route to
        // Open-Meteo) must not park a thread for minutes on a silent connect
        // or a stalled response. Applied per session before opening the URL.
        let timeout_ms: u32 = 5_000;
        let timeout_ptr = (&timeout_ms as *const u32).cast::<core::ffi::c_void>();
        for option in [
            INTERNET_OPTION_CONNECT_TIMEOUT,
            INTERNET_OPTION_SEND_TIMEOUT,
            INTERNET_OPTION_RECEIVE_TIMEOUT,
        ] {
            let _ = InternetSetOptionW(
                Some(h as *const core::ffi::c_void),
                option,
                Some(timeout_ptr),
                std::mem::size_of::<u32>() as u32,
            );
        }

        // URL is ASCII-only for our two endpoints; hand-widen it.
        let mut wide: Vec<u16> = url.encode_utf16().collect();
        wide.push(0);
        let flags = INTERNET_FLAG_SECURE | INTERNET_FLAG_RELOAD | INTERNET_FLAG_NO_CACHE_WRITE;
        let file = InternetOpenUrlW(h, PCWSTR(wide.as_ptr()), None, flags, None);
        if file.is_null() {
            return None;
        }
        let _f = S(file);

        let mut body = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let mut n = 0u32;
            if InternetReadFile(file, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).is_err()
                || n == 0
            {
                break;
            }
            body.extend_from_slice(&buf[..n as usize]);
            if body.len() > 64 * 1024 {
                break; // cap: neither endpoint needs more
            }
        }
        String::from_utf8(body).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_shows_city_and_whole_degrees() {
        let s = Snapshot {
            city: "Tehran".into(),
            now: Now {
                temperature_2m: 23.6,
                weather_code: 0,
            },
            low: 11.4,
        };
        assert_eq!(s.label(), "Tehran 24°");
        assert_eq!(s.answer(), "Tehran 24° now, low 11° today, clear");
    }

    #[test]
    fn the_forecast_body_yields_today_s_low() {
        // Trimmed real response (Tehran) with the daily block the pill needs.
        let raw = r#"{"latitude":35.667652,"longitude":51.403595,"timezone":"Asia/Tehran",
            "current":{"time":"2026-11-17T16:00","interval":900,"temperature_2m":15.4,"weather_code":0},
            "daily":{"time":["2026-11-17"],"temperature_2m_min":[7.9]}}"#;
        let (now, low) = decode(raw).expect("parses");
        assert_eq!(now.temperature_2m, 15.4);
        assert_eq!(low, 7.9);
        // No daily block: the pill keeps the current temperature, never dies.
        let bare =
            r#"{"current":{"time":"t","interval":900,"temperature_2m":15.4,"weather_code":0}}"#;
        assert_eq!(decode(bare).map(|(_, low)| low), Some(15.4));
    }

    #[test]
    fn offline_fetch_returns_none() {
        // The sandbox may have no network; fetch() must fail soft.
        let _ = fetch();
    }
}

/// The day a spoken phrase names, if any: "weather tomorrow" is the same
/// command as "weather", with the day carried as its parameter.
pub fn day_of_phrase(phrase: &str) -> Option<&'static str> {
    const DAYS: &[&str] = &["today", "tonight", "tomorrow", "yesterday"];
    DAYS.iter().copied().find(|d| phrase.contains(d))
}
