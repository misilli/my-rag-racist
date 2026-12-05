// Race Against Machine bot — faithful Rust port of mybot/bot.py.
// Zero external dependencies (std only), so it builds offline with plain cargo.
//
// Protocol: read JSON messages (one per line) on stdin; write
// "throttle steer boost" (space separated) per tick on stdout.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::io::{self, BufRead, Write};

// ---------------- minimal JSON (enough for init/tick messages) --------------

#[derive(Clone, Debug)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn as_f64(&self) -> f64 {
        match self {
            Json::Num(n) => *n,
            _ => 0.0,
        }
    }
    fn as_bool(&self) -> bool {
        match self {
            Json::Bool(b) => *b,
            _ => false,
        }
    }
    fn as_str(&self) -> &str {
        match self {
            Json::Str(s) => s,
            _ => "",
        }
    }
    fn as_arr(&self) -> &[Json] {
        match self {
            Json::Arr(a) => a,
            _ => &[],
        }
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn value(&mut self) -> Json {
        self.skip_ws();
        match self.b[self.i] {
            b'{' => self.obj(),
            b'[' => self.arr(),
            b'"' => Json::Str(self.string()),
            b't' => {
                self.i += 4;
                Json::Bool(true)
            }
            b'f' => {
                self.i += 5;
                Json::Bool(false)
            }
            b'n' => {
                self.i += 4;
                Json::Null
            }
            _ => Json::Num(self.number()),
        }
    }
    fn obj(&mut self) -> Json {
        self.i += 1;
        let mut kv = Vec::new();
        self.skip_ws();
        if self.b[self.i] == b'}' {
            self.i += 1;
            return Json::Obj(kv);
        }
        loop {
            self.skip_ws();
            let k = self.string();
            self.skip_ws();
            self.i += 1; // ':'
            let v = self.value();
            kv.push((k, v));
            self.skip_ws();
            match self.b[self.i] {
                b',' => self.i += 1,
                b'}' => {
                    self.i += 1;
                    break;
                }
                _ => break,
            }
        }
        Json::Obj(kv)
    }
    fn arr(&mut self) -> Json {
        self.i += 1;
        let mut a = Vec::new();
        self.skip_ws();
        if self.b[self.i] == b']' {
            self.i += 1;
            return Json::Arr(a);
        }
        loop {
            a.push(self.value());
            self.skip_ws();
            match self.b[self.i] {
                b',' => self.i += 1,
                b']' => {
                    self.i += 1;
                    break;
                }
                _ => break,
            }
        }
        Json::Arr(a)
    }
    fn string(&mut self) -> String {
        self.i += 1; // '"'
        let mut out = Vec::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            if c == b'"' {
                self.i += 1;
                break;
            }
            if c == b'\\' {
                self.i += 1;
                let e = self.b[self.i];
                match e {
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    b'/' => out.push(b'/'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'u' => {
                        let h = std::str::from_utf8(&self.b[self.i + 1..self.i + 5])
                            .ok()
                            .and_then(|h| u32::from_str_radix(h, 16).ok())
                            .unwrap_or(0);
                        if let Some(ch) = char::from_u32(h) {
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        self.i += 4;
                    }
                    _ => out.push(e),
                }
                self.i += 1;
            } else {
                out.push(c);
                self.i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    fn number(&mut self) -> f64 {
        let start = self.i;
        while self.i < self.b.len()
            && (self.b[self.i].is_ascii_digit()
                || matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E'))
        {
            self.i += 1;
        }
        std::str::from_utf8(&self.b[start..self.i])
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0)
    }
}

fn parse(s: &str) -> Json {
    let mut p = Parser {
        b: s.as_bytes(),
        i: 0,
    };
    p.value()
}

// ---------------- helpers ----------------

fn wrap(a: f64) -> f64 {
    (a + PI).rem_euclid(2.0 * PI) - PI
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

fn field(j: &Json, k: &str) -> f64 {
    j.get(k).map(|v| v.as_f64()).unwrap_or(0.0)
}
fn flag(j: &Json, k: &str) -> bool {
    j.get(k).map(|v| v.as_bool()).unwrap_or(false)
}

const DEFAULTS: &[(&str, f64)] = &[
    // Driving parameters, baked in. Tuned over 3-lap races, then a full 42-parameter CEM run
    // on mixed dry+rain, 2+3 lap races (including one 3-car race for the traffic parameters).
    ("mu", 0.9900428663612398),
    ("mu_gravel", 0.5671178369172448),
    ("safety", 0.9984955643962984),
    ("brake", 8.656294666189261),
    ("brake_gravel", 6.392162646347162),
    // Rain grip loss per surface at full rain (hidden in [0.25,0.40] / [0.10,0.20] / [0.20,0.30]).
    ("wet_loss_asphalt", 0.3407474595381587),
    ("wet_loss_gravel", 0.1378064663401555),
    ("wet_loss_grass", 0.238316121476108),
    // Online grip adaptation: learn the hidden per-race grip (mu and wetLoss) from the car's
    // sideways slip. The engine cancels all sideways velocity unless the tyres are at the limit,
    // so |vSide| ~ 0 means we still have margin, and |vSide| large means we are sliding.
    ("grip_enable", 1.0),
    ("grip_up", 0.0014920746377081742),
    ("grip_down", 0.0035199944750801426),
    ("grip_vgrip", 0.16938363262523354),
    ("grip_vslide", 1.1174558372206638),
    // Hidden mu is 0.95..1.15 and our base mu is ~0.99, so the useful scale is ~0.95..1.17.
    ("grip_min", 0.9530914415615607),
    ("grip_max", 1.167175008790344),
    ("grip_curv", 0.0024150345111836826),
    // Kerb cutting: how far past the track edge the line may reach on a kerbed side.
    // 0 = never use kerbs (tested slower, so kept at ~0).
    ("kerb_extra", 0.012073013068585346),
    ("vmax", 67.49370280759472),
    ("line_iters", 106.17968957597331),
    ("line_margin", 0.24204816202942772),
    ("ld_base", 10.703169473686101),
    ("ld_gain", 0.7911232395360877),
    ("ld_min", 9.938993905336726),
    ("ld_max", 34.823300589313355),
    ("steer_gain", 1.0757130394218553),
    ("thr_a", 0.7627662161667947),
    ("thr_b", 0.0905816466389667),
    ("thr_c", 0.3468716290110189),
    ("thr_d", 0.7004889641338624),
    ("thr_coast", 0.6235663034630632),
    ("brake_gain", 0.5914944673695939),
    ("brake_max", 0.9688370752518557),
    ("boost_k", 0.00305105750162007),
    ("boost_v", 19.535444003278272),
    ("boost_energy", 0.028733214778771533),
    ("boost_ahead_base", 40.19227370479357),
    ("boost_ahead_gain", 1.6120943017447429),
    // Physics gate for overboost: only push when the extra power still fits inside the
    // friction circle. boost_phys 0 = old behaviour, 1 = gate on.
    // boost_mu_scale > 1 = optimistic about the hidden grip (lets more pushes through).
    ("boost_phys", 1.0),
    ("boost_mu_scale", 1.15),
    // Minimum-time line (test): after the shortest-path band, locally move points to shorten
    // the predicted lap time, then smooth and keep the result only if it still wins.
    ("line_opt", 1.0),
    ("line_opt_step", 0.5),
    ("line_opt_sweeps", 3.0),
    ("line_smooth", 3.0),
    ("line_dbg", 0.0),
    ("atk_gap", 26.00052465981241),
    ("atk_off", 0.8675203854718437),
    ("atk_boost", 0.7901211649589576),
    ("side_clear", 2.164303794767859),
    ("taciz_gap", 29.946205827544798),
    ("ram_off", 1.095514002556938),
];

fn load_params() -> (HashMap<String, f64>, String) {
    let mut p: HashMap<String, f64> = DEFAULTS
        .iter()
        .map(|(k, v)| (k.to_string(), *v))
        .collect();
    let mut style = "dengeli".to_string();
    if let Ok(s) = std::fs::read_to_string("params.json") {
        if let Json::Obj(kv) = parse(&s) {
            for (k, v) in kv {
                if k == "style" {
                    style = v.as_str().to_string();
                } else if let Json::Num(n) = v {
                    p.insert(k, n);
                }
            }
        }
    }
    (p, style)
}

fn index_at(sline: &[f64], l: &[f64], total: f64, s0: f64) -> (usize, f64) {
    let n = sline.len();
    let s = s0.rem_euclid(total);
    let (mut lo, mut hi) = (0usize, n - 1);
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if sline[mid] <= s {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let i = lo;
    let frac = if l[i] > 1e-9 { (s - sline[i]) / l[i] } else { 0.0 };
    (i, frac)
}

fn point_at(
    x: &[f64],
    y: &[f64],
    sline: &[f64],
    l: &[f64],
    total: f64,
    s: f64,
) -> (f64, f64, usize) {
    let (i, f) = index_at(sline, l, total, s);
    let j = (i + 1) % x.len();
    (
        x[i] + f * (x[j] - x[i]),
        y[i] + f * (y[j] - y[i]),
        i,
    )
}

fn speed_at(v: &[f64], sline: &[f64], l: &[f64], total: f64, s: f64) -> f64 {
    let (i, _) = index_at(sline, l, total, s);
    let j = (i + 1) % v.len();
    v[i].min(v[j])
}

fn locate(
    x: &[f64],
    y: &[f64],
    sline: &[f64],
    l: &[f64],
    px: f64,
    py: f64,
    hint: usize,
) -> (f64, usize, f64) {
    let n = x.len();
    let mut best = f64::INFINITY;
    let mut bi = hint;
    let mut bt = 0.0;
    let lo: i64 = if n > 91 { -45 } else { -(n as i64) };
    let hi: i64 = if n > 91 { 45 } else { n as i64 };
    let mut off = lo;
    while off <= hi {
        let i = ((hint as i64 + off).rem_euclid(n as i64)) as usize;
        let j = (i + 1) % n;
        let dx = x[j] - x[i];
        let dy = y[j] - y[i];
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 1e-12 {
            ((px - x[i]) * dx + (py - y[i]) * dy) / l2
        } else {
            0.0
        };
        let t = clamp(t, 0.0, 1.0);
        let cx = x[i] + t * dx;
        let cy = y[i] + t * dy;
        let d2 = (px - cx) * (px - cx) + (py - cy) * (py - cy);
        if d2 < best {
            best = d2;
            bi = i;
            bt = t;
        }
        off += 1;
    }
    if best > 400.0 {
        for i in 0..n {
            let j = (i + 1) % n;
            let dx = x[j] - x[i];
            let dy = y[j] - y[i];
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 1e-12 {
                ((px - x[i]) * dx + (py - y[i]) * dy) / l2
            } else {
                0.0
            };
            let t = clamp(t, 0.0, 1.0);
            let cx = x[i] + t * dx;
            let cy = y[i] + t * dy;
            let d2 = (px - cx) * (px - cx) + (py - cy) * (py - cy);
            if d2 < best {
                best = d2;
                bi = i;
                bt = t;
            }
        }
    }
    (sline[bi] + bt * l[bi], bi, best.sqrt())
}

/// Tyre grip wear factor at a given total distance (1.0 = fresh tyres).
fn tyre_grip_factor(distance: f64, tyre_life: f64, tyre_wear: f64, tyre_cliff: f64, tyre_cliff_len: f64) -> f64 {
    let used = distance.min(tyre_life) / tyre_life;
    let mut g = 1.0 - tyre_wear * used;
    if distance > tyre_life {
        g *= 1.0 - tyre_cliff * (1.0_f64).min((distance - tyre_life) / tyre_cliff_len);
    }
    g.max(0.1)
}

/// Predicted dry lap time of a candidate line under the same speed model as the bot.
/// Used only at init, to turn the shortest-path band into a minimum-time line.
fn line_time(
    cx: &[f64],
    cy: &[f64],
    surf: &[i64],
    mu_a: f64,
    mu_g: f64,
    g: f64,
    vmax: f64,
    safety: f64,
    brake: f64,
    brake_g: f64,
) -> f64 {
    let n = cx.len();
    let mut l = vec![0.0; n];
    let mut hd = vec![0.0; n];
    for i in 0..n {
        let j = (i + 1) % n;
        let dx = cx[j] - cx[i];
        let dy = cy[j] - cy[i];
        l[i] = (dx * dx + dy * dy).sqrt().max(1e-6);
        hd[i] = dy.atan2(dx);
    }
    let mut k = vec![0.0; n];
    for i in 0..n {
        let a = (i + n - 1) % n;
        let ds = (0.5 * (l[a] + l[i])).max(1e-6);
        k[i] = wrap(hd[i] - hd[a]) / ds;
    }
    let mut sm = vec![0.0; n];
    for i in 0..n {
        sm[i] = 0.25 * k[(i + n - 1) % n] + 0.5 * k[i] + 0.25 * k[(i + 1) % n];
    }
    let mut v = vec![0.0; n];
    for i in 0..n {
        let m = if surf[i] == 1 { mu_g } else { mu_a };
        let kk = sm[i].abs();
        v[i] = if kk < 1e-4 {
            vmax
        } else {
            ((m * g / kk).sqrt() * safety).min(vmax)
        };
    }
    for _ in 0..2 {
        for i in (0..n).rev() {
            let j = (i + 1) % n;
            let b = if surf[i] == 1 { brake_g } else { brake };
            let cap = (v[j] * v[j] + 2.0 * b * l[i]).sqrt();
            if cap < v[i] {
                v[i] = cap;
            }
        }
    }
    let mut t = 0.0;
    for i in 0..n {
        t += l[i] / v[i].max(1e-6);
    }
    t
}

fn main() {
    let (p, style) = load_params();
    let grip_debug = std::env::var("RAM_GRIP_DEBUG").is_ok();

    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let init_line = match lines.next() {
        Some(Ok(s)) => s,
        _ => return,
    };
    let init = parse(&init_line);
    let me = init.get("you").map(|v| v.as_f64()).unwrap_or(0.0) as i64;

    let track = init.get("track").unwrap_or(&Json::Null);
    let pts = track.get("points").map(|v| v.as_arr()).unwrap_or(&[]);
    let n = pts.len();
    let mut xs = vec![0.0; n];
    let mut ys = vec![0.0; n];
    let mut ws = vec![0.0; n];
    let mut surf = vec![0i64; n];
    let mut kerb = vec![0i64; n];
    for (i, pt) in pts.iter().enumerate() {
        let a = pt.as_arr();
        xs[i] = a.get(0).map(|v| v.as_f64()).unwrap_or(0.0);
        ys[i] = a.get(1).map(|v| v.as_f64()).unwrap_or(0.0);
        ws[i] = a.get(2).map(|v| v.as_f64()).unwrap_or(0.0);
        surf[i] = a.get(3).map(|v| v.as_f64()).unwrap_or(0.0) as i64;
        // 0 none, 1 kerb on the left, 2 kerb on the right (as seen driving forward).
        kerb[i] = a.get(4).map(|v| v.as_f64()).unwrap_or(0.0) as i64;
    }

    let c = init.get("constants").unwrap_or(&Json::Null);
    let g = field(c, "G");
    let g = if g == 0.0 { 9.81 } else { g };
    let car_radius = field(c, "CAR_RADIUS");
    let car_radius = if car_radius == 0.0 { 1.5 } else { car_radius };
    let yaw_max = field(c, "YAW_MAX");
    let yaw_max = if yaw_max == 0.0 { 2.0 } else { yaw_max };
    let yaw_full_speed = field(c, "YAW_FULL_SPEED");
    let yaw_full_speed = if yaw_full_speed == 0.0 { 8.0 } else { yaw_full_speed };
    // Kerbs: a 2 m strip just outside the track edge, with a bit less grip than asphalt.
    let kerb_grip = field(c, "KERB_GRIP");
    let kerb_grip = if kerb_grip == 0.0 { 0.85 } else { kerb_grip };
    let kerb_width = field(c, "KERB_WIDTH");
    let kerb_width = if kerb_width == 0.0 { 2.0 } else { kerb_width };

    // Tyre wear + engine constants (all sent in init.constants).
    let tyre_grip = field(c, "TYRE_GRIP");
    let tyre_grip = if tyre_grip == 0.0 { 1.0 } else { tyre_grip };
    let tyre_life = field(c, "TYRE_LIFE");
    let tyre_life = if tyre_life == 0.0 { 8000.0 } else { tyre_life };
    let tyre_wear = field(c, "TYRE_WEAR");
    let tyre_wear = if tyre_wear == 0.0 { 0.03 } else { tyre_wear };
    let tyre_cliff = field(c, "TYRE_CLIFF");
    let tyre_cliff = if tyre_cliff == 0.0 { 0.2 } else { tyre_cliff };
    let tyre_cliff_len = field(c, "TYRE_CLIFF_LENGTH");
    let tyre_cliff_len = if tyre_cliff_len == 0.0 { 800.0 } else { tyre_cliff_len };
    // Engine constants, used by the boost physics gate.
    let engine_accel = field(c, "ENGINE_ACCEL");
    let engine_accel = if engine_accel == 0.0 { 9.0 } else { engine_accel };
    let engine_power = field(c, "ENGINE_POWER");
    let engine_power = if engine_power == 0.0 { 225.0 } else { engine_power };
    let damage_power_loss = field(c, "DAMAGE_POWER_LOSS");
    let damage_power_loss = if damage_power_loss == 0.0 { 0.5 } else { damage_power_loss };
    let overboost_share = field(c, "OVERBOOST_SHARE");
    let downforce = field(c, "DOWNFORCE");
    // Tyre wear only matters over 3+ laps (qualifying is 2 laps, negligible wear).
    let laps = init.get("laps").map(|v| v.as_f64()).unwrap_or(2.0) as i64;
    let use_tyre_wear = laps >= 3;

    // Wet tyres keep 70% of the grip when it rains (rain's grip loss is scaled by WET_TYRE_LOSS).
    let tyres_name = init
        .get("setup")
        .and_then(|s| s.get("tyres"))
        .map(|v| v.as_str())
        .unwrap_or("");
    let is_wet_tyre = tyres_name == "wet";
    let wet_share = if is_wet_tyre { 0.30 } else { 1.0 };

    // Estimates of the hidden per-race rain grip loss, per surface (asphalt, gravel, grass).
    let wet_loss_asphalt = p["wet_loss_asphalt"];
    let wet_loss_gravel = p["wet_loss_gravel"];
    let wet_loss_grass = p["wet_loss_grass"];

    // Online grip adaptation settings (see DEFAULTS). Only used over 3+ laps: qualifying is
    // 2 laps and is already well tuned, while the 3-lap final is where adaptation pays off.
    let grip_enable = p["grip_enable"] > 0.5 && laps >= 3;
    let grip_up = p["grip_up"];
    let grip_down = p["grip_down"];
    let grip_vgrip = p["grip_vgrip"];
    let grip_vslide = p["grip_vslide"];
    let grip_min = p["grip_min"];
    let grip_max = p["grip_max"];
    let grip_curv = p["grip_curv"];

    // Kerb cutting: how far past the track edge the racing line may reach on a kerbed side.
    // 0 = never use kerbs (baseline). A small value uses them gently, without kinks.
    let kerb_extra = p["kerb_extra"];
    let kerb_on = kerb_extra > 0.05;

    let mu_asphalt = p["mu"];
    let mu_gravel = p["mu_gravel"];

    // centerline geometry
    let mut tx = vec![0.0; n];
    let mut ty = vec![0.0; n];
    for i in 0..n {
        let a = (i + n - 1) % n;
        let b = (i + 1) % n;
        let dx = xs[b] - xs[a];
        let dy = ys[b] - ys[a];
        let mut d = (dx * dx + dy * dy).sqrt();
        if d < 1e-9 {
            d = 1.0;
        }
        tx[i] = dx / d;
        ty[i] = dy / d;
    }
    let mut nx = vec![0.0; n];
    let mut ny = vec![0.0; n];
    for i in 0..n {
        nx[i] = -ty[i];
        ny[i] = tx[i];
    }
    // Asymmetric line limits: the side that has a kerb may reach onto it (a shorter path,
    // at the cost of KERB_GRIP less grip there).
    let mut lim_left = vec![0.0; n];
    let mut lim_right = vec![0.0; n];
    for i in 0..n {
        let base = (ws[i] * 0.5 - car_radius - p["line_margin"]).max(0.0);
        let kerb_lim = (ws[i] * 0.5 + kerb_extra).min(ws[i] * 0.5 + kerb_width);
        lim_left[i] = if kerb_on && kerb[i] == 1 { kerb_lim } else { base };
        lim_right[i] = if kerb_on && kerb[i] == 2 { kerb_lim } else { base };
    }

    // racing line: elastic band
    let mut bigx = xs.clone();
    let mut bigy = ys.clone();
    for _ in 0..(p["line_iters"] as usize) {
        let mut nxx = vec![0.0; n];
        let mut nyy = vec![0.0; n];
        for i in 0..n {
            let a = (i + n - 1) % n;
            let b = (i + 1) % n;
            let mx = 0.5 * (bigx[a] + bigx[b]);
            let my = 0.5 * (bigy[a] + bigy[b]);
            let mut d = (mx - xs[i]) * nx[i] + (my - ys[i]) * ny[i];
            d = clamp(d, -lim_right[i], lim_left[i]);
            nxx[i] = xs[i] + nx[i] * d;
            nyy[i] = ys[i] + ny[i] * d;
        }
        bigx = nxx;
        bigy = nyy;
    }
    let mut x = bigx;
    let mut y = bigy;

    // Minimum-time line: the elastic band above minimises length, not time.  Move each point
    // along its normal while that shortens the predicted lap time under the same speed model
    // (the profile used below).  Then smooth the line once and keep it only if it still beats
    // the band, so a model-only wiggle cannot get through.
    if p["line_opt"] > 0.5 {
        let mu_a = mu_asphalt;
        let mu_g = mu_gravel;
        let vmax_l = p["vmax"];
        let safety_l = p["safety"];
        let brake_l = p["brake"];
        let brake_g_l = p["brake_gravel"];
        let t_band = line_time(&x, &y, &surf, mu_a, mu_g, g, vmax_l, safety_l, brake_l, brake_g_l);
        let mut lx = x.clone();
        let mut ly = y.clone();
        let mut best = t_band;
        let mut step = p["line_opt_step"];
        let sweeps = p["line_opt_sweeps"].max(1.0) as usize;
        for _ in 0..sweeps {
            for i in 0..n {
                let off0 = (lx[i] - xs[i]) * nx[i] + (ly[i] - ys[i]) * ny[i];
                let mut best_off = off0;
                for sgn in [-1.0_f64, 1.0] {
                    let cand = clamp(off0 + sgn * step, -lim_right[i], lim_left[i]);
                    if (cand - off0).abs() < 1e-9 {
                        continue;
                    }
                    lx[i] = xs[i] + nx[i] * cand;
                    ly[i] = ys[i] + ny[i] * cand;
                    let t = line_time(
                        &lx, &ly, &surf, mu_a, mu_g, g, vmax_l, safety_l, brake_l, brake_g_l,
                    );
                    if t < best - 1e-9 {
                        best = t;
                        best_off = cand;
                    }
                }
                lx[i] = xs[i] + nx[i] * best_off;
                ly[i] = ys[i] + ny[i] * best_off;
            }
            step *= 0.5;
        }
        let mut sx = vec![0.0; n];
        let mut sy = vec![0.0; n];
        let sm_mode = p["line_smooth"];
        for i in 0..n {
            if sm_mode < 0.5 {
                sx[i] = lx[i];
                sy[i] = ly[i];
            } else if sm_mode < 4.5 {
                let a = (i + n - 1) % n;
                let c = (i + 1) % n;
                sx[i] = 0.25 * lx[a] + 0.5 * lx[i] + 0.25 * lx[c];
                sy[i] = 0.25 * ly[a] + 0.5 * ly[i] + 0.25 * ly[c];
            } else {
                let a = (i + n - 2) % n;
                let b = (i + n - 1) % n;
                let c = (i + 1) % n;
                let d = (i + 2) % n;
                sx[i] = (lx[a] + 4.0 * lx[b] + 6.0 * lx[i] + 4.0 * lx[c] + lx[d]) / 16.0;
                sy[i] = (ly[a] + 4.0 * ly[b] + 6.0 * ly[i] + 4.0 * ly[c] + ly[d]) / 16.0;
            }
            let off = clamp(
                (sx[i] - xs[i]) * nx[i] + (sy[i] - ys[i]) * ny[i],
                -lim_right[i],
                lim_left[i],
            );
            sx[i] = xs[i] + nx[i] * off;
            sy[i] = ys[i] + ny[i] * off;
        }
        let t_smooth = line_time(&sx, &sy, &surf, mu_a, mu_g, g, vmax_l, safety_l, brake_l, brake_g_l);
        if t_smooth < t_band - 1e-6 {
            x = sx;
            y = sy;
            if p["line_dbg"] > 0.5 {
                eprintln!("LINE band={:.3}s opt={:.3}s smooth={:.3}s", t_band, best, t_smooth);
            }
        } else if p["line_dbg"] > 0.5 {
            eprintln!("LINE rejected band={:.3}s opt={:.3}s smooth={:.3}s", t_band, best, t_smooth);
        }
    }

    // Which racing-line points actually ride on a kerb (car centre beyond the track edge).
    let mut on_kerb_pt = vec![false; n];
    if kerb_on {
        for i in 0..n {
            let loff = (x[i] - xs[i]) * nx[i] + (y[i] - ys[i]) * ny[i];
            if (kerb[i] == 1 && loff > ws[i] * 0.5) || (kerb[i] == 2 && -loff > ws[i] * 0.5) {
                on_kerb_pt[i] = true;
            }
        }
    }

    // racing line geometry
    let mut l = vec![0.0; n];
    let mut sline = vec![0.0; n];
    for i in 0..n {
        let j = (i + 1) % n;
        l[i] = ((x[j] - x[i]).powi(2) + (y[j] - y[i]).powi(2)).sqrt();
    }
    let mut acc = 0.0;
    for i in 0..n {
        sline[i] = acc;
        acc += l[i];
    }
    let total = acc;

    let mut hd = vec![0.0; n];
    for i in 0..n {
        let j = (i + 1) % n;
        hd[i] = (y[j] - y[i]).atan2(x[j] - x[i]);
    }
    let mut curv = vec![0.0; n];
    for i in 0..n {
        let a = (i + n - 1) % n;
        let mut ds = 0.5 * (l[a] + l[i]);
        if ds < 1e-6 {
            ds = 1e-6;
        }
        curv[i] = wrap(hd[i] - hd[a]) / ds;
    }
    let mut sm = vec![0.0; n];
    for i in 0..n {
        sm[i] = 0.25 * curv[(i + n - 1) % n] + 0.5 * curv[i] + 0.25 * curv[(i + 1) % n];
    }
    curv = sm;

    // speed profile (rebuilt per lap to account for tyre wear and damage)
    let vmax = p["vmax"];
    let safety = p["safety"];
    let brake = p["brake"];
    let brake_gravel = p["brake_gravel"];
    // Rain scales both cornering grip and braking (the engine's friction circle limits both).
    // The per-surface online grip scale (learned from slip) multiplies both as well.
    let build_speed = |grip_scale: f64, rain: f64, scale_a: f64, scale_g: f64| -> Vec<f64> {
        let vmax_eff = vmax;
        let mut vv = vec![0.0; n];
        for i in 0..n {
            let (base_mu, wet_loss, surf_scale) = if on_kerb_pt[i] {
                (mu_asphalt * kerb_grip, wet_loss_asphalt, scale_a)
            } else if surf[i] == 1 {
                (mu_gravel, wet_loss_gravel, scale_g)
            } else if surf[i] == 2 {
                (mu_asphalt, wet_loss_grass, scale_a)
            } else {
                (mu_asphalt, wet_loss_asphalt, scale_a)
            };
            let rain_scale = 1.0 - rain * wet_loss * wet_share;
            let mu = base_mu * tyre_grip * grip_scale * rain_scale * surf_scale;
            let k = curv[i].abs();
            let sp = if k < 1e-4 {
                vmax_eff
            } else {
                let t = (mu * g / k).sqrt() * safety;
                if t > vmax_eff {
                    vmax_eff
                } else {
                    t
                }
            };
            vv[i] = sp;
        }
        for _ in 0..2 {
            for i in (0..n).rev() {
                let j = (i + 1) % n;
                let (base_b, wet_loss, surf_scale) = if on_kerb_pt[i] {
                    (brake * kerb_grip, wet_loss_asphalt, scale_a)
                } else if surf[i] == 1 {
                    (brake_gravel, wet_loss_gravel, scale_g)
                } else if surf[i] == 2 {
                    (brake, wet_loss_grass, scale_a)
                } else {
                    (brake, wet_loss_asphalt, scale_a)
                };
                let b = base_b * (1.0 - rain * wet_loss * wet_share) * surf_scale;
                let cap = (vv[j] * vv[j] + 2.0 * b * l[i]).sqrt();
                if cap < vv[i] {
                    vv[i] = cap;
                }
            }
        }
        vv
    };
    let mut v = build_speed(1.0, 0.0, 1.0, 1.0);
    let mut last_rain = 0.0_f64;
    let mut grip_a = 1.0_f64;
    let mut grip_g = 1.0_f64;
    let mut last_thr = 0.0_f64;
    let mut tick_no = 0i64;

    let mut hint = 0usize;
    let mut stuck_ticks = 0i32;
    let mut rev_ticks = 0i32;

    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in lines {
        let line = match line {
            Ok(s) => s,
            Err(_) => break,
        };
        let msg = parse(&line);
        if msg.get("type").map(|v| v.as_str()) != Some("tick") {
            continue;
        }
        let cars = msg.get("cars").map(|v| v.as_arr()).unwrap_or(&[]);
        let mut mycar: Option<&Json> = None;
        for cc in cars {
            if cc.get("id").map(|v| v.as_f64()).unwrap_or(-1.0) as i64 == me {
                mycar = Some(cc);
                break;
            }
        }
        let car = match mycar {
            Some(c) => c,
            None => continue,
        };

        let cx = field(car, "x");
        let cy = field(car, "y");
        let heading = field(car, "heading");
        let vx = field(car, "vx");
        let vy = field(car, "vy");
        let speed = (vx * vx + vy * vy).sqrt();
        let vlong = vx * heading.cos() + vy * heading.sin();
        // Sideways velocity: the engine cancels it completely unless the tyres are at the limit.
        let vside = vx * (-heading.sin()) + vy * heading.cos();

        // Rain is sent every tick; rebuild the speed profile when it changes (and every tick on
        // 3+ lap races, to track tyre wear, or when online grip adaptation is on).
        let rain = clamp(field(&msg, "rain"), 0.0, 1.0);
        let gf = if use_tyre_wear {
            tyre_grip_factor(field(car, "distance"), tyre_life, tyre_wear, tyre_cliff, tyre_cliff_len)
        } else {
            1.0
        };

        let (s, idx, _dist) = locate(&x, &y, &sline, &l, cx, cy, hint);
        hint = idx;

        let surface = field(car, "surface") as i64;

        // Online grip adaptation. Small |vSide| while cornering near the limit means the tyres
        // still have margin (hidden grip is higher than assumed); a large |vSide| means sliding
        // (hidden grip is lower). Adapt per surface (asphalt/kerb vs gravel).
        // Only learn from steady cornering: hard braking/acceleration also use grip (friction
        // circle) and create slip that says nothing about the lateral grip limit.
        if grip_enable && speed > 8.0 && last_thr.abs() < 0.35 {
            let vs = vside.abs();
            let khere = curv[idx].abs();
            let mu_est = if surface == 1 { mu_gravel * grip_g } else { mu_asphalt * grip_a };
            let near_limit = khere > grip_curv && speed * speed * khere > 0.5 * mu_est * g;
            if surface == 1 {
                if vs > grip_vslide {
                    grip_g = (grip_g - grip_down * (vs - grip_vslide).min(2.0)).max(grip_min);
                } else if vs < grip_vgrip && near_limit {
                    grip_g = (grip_g + grip_up).min(grip_max);
                }
            } else if surface == 0 || surface == 3 {
                if vs > grip_vslide {
                    grip_a = (grip_a - grip_down * (vs - grip_vslide).min(2.0)).max(grip_min);
                } else if vs < grip_vgrip && near_limit {
                    grip_a = (grip_a + grip_up).min(grip_max);
                }
            }
        }

        if use_tyre_wear || grip_enable || (rain - last_rain).abs() > 1e-6 {
            v = build_speed(gf, rain, grip_a, grip_g);
            last_rain = rain;
        }

        tick_no += 1;
        if grip_debug && tick_no % 200 == 0 {
            eprintln!(
                "GRIP t={} a={:.3} g={:.3} vs={:.2} rain={:.2}",
                tick_no,
                grip_a,
                grip_g,
                vside.abs(),
                rain
            );
        }

        let target = if surface == 2 {
            8.0
        } else {
            speed_at(&v, &sline, &l, total, s + (1.5_f64).max(speed * 0.18))
        };

        // traffic awareness
        let my_dist = field(car, "distance");
        let fx = heading.cos();
        let fy = heading.sin();
        let rx = -fy;
        let ry = fx;
        // (gap, lat, damage)
        let mut car_ahead: Option<(f64, f64, f64)> = None;
        let mut car_behind: Option<(f64, f64, f64)> = None;
        let mut car_side: Option<f64> = None;
        for other in cars {
            if other.get("id").map(|v| v.as_f64()).unwrap_or(-1.0) as i64 == me
                || flag(other, "finished")
                || flag(other, "dnf")
            {
                continue;
            }
            let ds = field(other, "distance") - my_dist;
            if ds.abs() > 45.0 {
                continue;
            }
            let dx = field(other, "x") - cx;
            let dy = field(other, "y") - cy;
            let lon = dx * fx + dy * fy;
            let lat = dx * rx + dy * ry;
            if lat.abs() > 7.0 {
                continue;
            }
            if ds > 0.5 && ds < 35.0 && lon > 0.0 {
                if car_ahead.is_none() || ds < car_ahead.unwrap().0 {
                    car_ahead = Some((ds, lat, field(other, "damage")));
                }
            } else if ds > -30.0 && ds < -0.5 && lon < 0.0 {
                if car_behind.is_none() || ds > car_behind.unwrap().0 {
                    car_behind = Some((ds, lat, field(other, "damage")));
                }
            }
            if ds.abs() < 5.0 && lat.abs() < 4.5 {
                if car_side.is_none() || lat.abs() < car_side.unwrap().abs() {
                    car_side = Some(lat);
                }
            }
        }

        let max_off = (ws[idx] * 0.5 - car_radius - 0.35).max(0.0);
        let line_off = (x[idx] - xs[idx]) * nx[idx] + (y[idx] - ys[idx]) * ny[idx];
        let mut off = 0.0_f64;
        let mut speed_scale = 1.0_f64;

        if style == "agresif" {
            if let Some((gap, lat_a, _)) = car_ahead {
                if gap < p["atk_gap"] {
                    off = (if lat_a <= 0.0 { 1.0 } else { -1.0 }) * max_off * p["atk_off"];
                }
            }
            if let Some(lat) = car_side {
                off = (if lat > 0.0 { -1.0 } else { 1.0 }) * max_off.min(p["side_clear"]);
            }
        } else if style == "defansif" {
            if let Some((gap, _, _)) = car_behind {
                if car_ahead.is_none() && gap > -16.0 {
                    let (i_in, _) = index_at(&sline, &l, total, s + 16.0);
                    off = (if curv[i_in] >= 0.0 { 1.0 } else { -1.0 }) * max_off * 0.55;
                }
            }
            if let Some((gap, _, dmg)) = car_ahead {
                if gap < 20.0 {
                    speed_scale = 0.96;
                    if gap < 7.0 {
                        speed_scale = 0.90;
                    }
                    if dmg > 0.5 {
                        speed_scale = speed_scale.min(0.94);
                    }
                }
            }
            if let Some(lat) = car_side {
                off = (if lat > 0.0 { -1.0 } else { 1.0 }) * max_off.min(p["side_clear"] * 0.8);
            }
        } else if style == "taciz" {
            if let Some((gap, lat_a, _)) = car_ahead {
                if gap < p["taciz_gap"] {
                    let side = if lat_a >= 0.0 { 1.0 } else { -1.0 };
                    off = clamp(lat_a + side * p["ram_off"], -max_off, max_off);
                }
            }
            if let Some(lat) = car_side {
                off = clamp(lat, -max_off, max_off);
            }
        } else if style == "adaptif" {
            if let Some((gap, lat_a, _)) = car_ahead {
                if gap < p["atk_gap"] {
                    off = (if lat_a <= 0.0 { 1.0 } else { -1.0 }) * max_off * p["atk_off"];
                    if let Some(lat) = car_side {
                        off = (if lat > 0.0 { -1.0 } else { 1.0 }) * max_off.min(p["side_clear"]);
                    }
                }
            } else if let Some((gap, _, _)) = car_behind {
                if gap > -16.0 {
                    let (i_in, _) = index_at(&sline, &l, total, s + 16.0);
                    off = (if curv[i_in] >= 0.0 { 1.0 } else { -1.0 }) * max_off * 0.55;
                    if let Some(lat) = car_side {
                        off = (if lat > 0.0 { -1.0 } else { 1.0 }) * max_off.min(p["side_clear"] * 0.8);
                    }
                }
            } else {
                if let Some(lat) = car_side {
                    off = (if lat > 0.0 { -1.0 } else { 1.0 }) * max_off.min(p["side_clear"] * 0.6);
                }
                if let Some((gap, _, _)) = car_ahead {
                    if gap < 6.0 && speed > 4.0 {
                        speed_scale = 0.97;
                    }
                }
            }
        } else {
            // dengeli
            if let Some(lat) = car_side {
                off = (if lat > 0.0 { -1.0 } else { 1.0 }) * max_off.min(p["side_clear"] * 0.6);
            }
            if let Some((gap, _, _)) = car_ahead {
                if gap < 6.0 && speed > 4.0 {
                    speed_scale = 0.97;
                }
            }
        }

        off = clamp(off, -(max_off + line_off), max_off - line_off);
        let target = target * speed_scale;

        // steering: pure pursuit
        let ld = clamp(
            p["ld_base"] + p["ld_gain"] * speed,
            p["ld_min"],
            p["ld_max"],
        );
        let (mut txp, mut typ, ipt) = point_at(&x, &y, &sline, &l, total, s + ld);
        if off != 0.0 {
            txp += nx[ipt] * off;
            typ += ny[ipt] * off;
        }
        let alpha = wrap((typ - cy).atan2(txp - cx) - heading);
        let turn_scale = clamp(vlong.abs() / yaw_full_speed, 0.08, 1.0);
        let denom = yaw_max * turn_scale;
        let k_pp = 2.0 * alpha.sin() / ld;
        let mut steer = clamp(p["steer_gain"] * vlong * k_pp / denom, -1.0, 1.0);

        // throttle
        let err = target - speed;
        let mut thr = if err > p["thr_a"] {
            1.0
        } else if err > p["thr_b"] {
            clamp(p["thr_c"] + err * p["thr_d"], 0.0, 1.0)
        } else if err > -p["thr_coast"] {
            0.0
        } else {
            clamp(err * p["brake_gain"], -p["brake_max"], 0.0)
        };

        // boost
        let mut boost = 0i32;
        let energy = field(car, "energy");
        let mut boost_v = p["boost_v"];
        let mut boost_k = p["boost_k"];
        if (style == "agresif" || style == "taciz" || style == "adaptif")
            && car_ahead.is_some()
            && car_ahead.unwrap().0 < 30.0
        {
            boost_v *= p["atk_boost"];
            boost_k *= 1.50;
        } else if (style == "defansif" || style == "adaptif") && car_behind.is_some() && car_ahead.is_none() {
            boost_k *= 0.80;
        }
        // Physics gate for overboost: the engine's acceleration and the tyres share one
        // friction circle.  Overboost asks for 1.35x the engine, so if that request is above
        // mu*g the engine scales the whole thing by 0.8 and the car accelerates LESS than
        // without boost.  Only start a push when the request fits inside the grip budget.
        let mut phys_ok = true;
        if p["boost_phys"] > 0.5 {
            let wet_loss_here = if surface == 1 { wet_loss_gravel } else { wet_loss_asphalt };
            let rain_scale = 1.0 - rain * wet_loss_here * wet_share;
            let mu_here = if surface == 1 {
                mu_gravel * grip_g
            } else if surface == 3 {
                mu_asphalt * grip_a * kerb_grip
            } else {
                mu_asphalt * grip_a
            };
            let mu_here = mu_here * gf * rain_scale * (1.0 + downforce * speed * speed).max(0.5);
            let power = 1.0 - damage_power_loss * field(car, "damage");
            let base = engine_accel.min(engine_power / speed.max(1.0)) * power;
            phys_ok = base * (1.0 + overboost_share) <= mu_here * g * p["boost_mu_scale"];
        }
        if (surface == 0 || surface == 1 || surface == 3)
            && energy > p["boost_energy"]
            && speed > boost_v
            && phys_ok
        {
            let ahead = p["boost_ahead_base"] + speed * p["boost_ahead_gain"];
            let mut k_ahead = 0.0;
            let mut ss = s;
            while ss < s + ahead {
                let (i2, _) = index_at(&sline, &l, total, ss);
                let ak = curv[i2].abs();
                if ak > k_ahead {
                    k_ahead = ak;
                }
                ss += 5.0;
            }
            if k_ahead < boost_k {
                boost = 1;
            }
        }

        // stuck recovery
        if speed < 0.6 && thr > 0.5 {
            stuck_ticks += 1;
            if stuck_ticks > 40 {
                thr = -1.0;
                steer = -steer;
                rev_ticks = 20;
            }
        } else {
            stuck_ticks = 0;
        }
        if rev_ticks > 0 {
            thr = -1.0;
            rev_ticks -= 1;
            if rev_ticks == 0 {
                stuck_ticks = 0;
            }
        }

        last_thr = thr;
        writeln!(out, "{:.3} {:.4} {}", thr, steer, boost).ok();
        out.flush().ok();
    }
}
