// 오디오 효과 (모두 스테레오 f32, 스트리밍 처리)
// 미리듣기와 내보내기가 같은 코드를 쓰므로 들리는 그대로 저장됩니다.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::PI;

#[path = "dsp/extra.rs"]
pub mod extra;

pub type Fr = [f32; 2];

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq, Default)]
pub struct FxSpec {
    pub t: String,
    #[serde(default)]
    pub p: BTreeMap<String, f64>,
}

impl FxSpec {
    fn g(&self, k: &str, def: f64) -> f64 {
        self.p.get(k).copied().filter(|v| v.is_finite()).unwrap_or(def)
    }
}

pub fn db(v: f64) -> f64 {
    10f64.powf(v / 20.0)
}

pub trait Fx: Send {
    fn process(&mut self, b: &mut [Fr]);
    /// 매개변수만 바꿈 (내부 상태는 유지)
    fn set(&mut self, s: &FxSpec);
    /// 출력이 늦어지는 샘플 수 (렌더러가 보정)
    fn latency(&self) -> usize {
        0
    }
    fn boxed(&self) -> Box<dyn Fx>;
}

/// 소리가 끝난 뒤 남는 울림 길이(초)
pub fn tail_secs(s: &FxSpec) -> f64 {
    match s.t.as_str() {
        "reverb" => s.g("decay", 1.8) + s.g("pre", 10.0) / 1000.0,
        "echo" => {
            let fb = (s.g("fb", 40.0) / 100.0).clamp(0.0, 0.95);
            let t = s.g("time", 300.0) / 1000.0;
            let n = if fb < 0.01 { 1.0 } else { ((0.001f64).ln() / fb.ln()).max(1.0) + 1.0 };
            (t * n).min(12.0)
        }
        "delay" => extra::delay_times(s).last().copied().unwrap_or(0.0) + 0.06,
        "chorus" | "flanger" | "phaser" | "vibrato" | "wah" | "vocoder" => 0.05,
        _ => 0.0,
    }
}

// ---------- 바이쿼드 필터 ----------
#[derive(Clone, Copy)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z: [[f64; 2]; 2],
}

impl Biquad {
    pub fn raw(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Biquad { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0, z: [[0.0; 2]; 2] }
    }
    fn w(sr: f64, f: f64) -> (f64, f64) {
        let w = 2.0 * PI * f.clamp(5.0, sr * 0.49) / sr;
        (w.cos(), w.sin())
    }
    pub fn lowpass(sr: f64, f: f64, q: f64) -> Self {
        let (c, s) = Self::w(sr, f);
        let al = s / (2.0 * q);
        Self::raw((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al)
    }
    pub fn highpass(sr: f64, f: f64, q: f64) -> Self {
        let (c, s) = Self::w(sr, f);
        let al = s / (2.0 * q);
        Self::raw((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al)
    }
    pub fn peak(sr: f64, f: f64, q: f64, g: f64) -> Self {
        let (c, s) = Self::w(sr, f);
        let a = 10f64.powf(g / 40.0);
        let al = s / (2.0 * q);
        Self::raw(1.0 + al * a, -2.0 * c, 1.0 - al * a, 1.0 + al / a, -2.0 * c, 1.0 - al / a)
    }
    pub fn lowshelf(sr: f64, f: f64, g: f64) -> Self {
        let (c, s) = Self::w(sr, f);
        let a = 10f64.powf(g / 40.0);
        let k = 2.0 * a.sqrt() * (s / 2.0 * 2f64.sqrt());
        Self::raw(
            a * ((a + 1.0) - (a - 1.0) * c + k),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - k),
            (a + 1.0) + (a - 1.0) * c + k,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - k,
        )
    }
    pub fn highshelf(sr: f64, f: f64, g: f64) -> Self {
        let (c, s) = Self::w(sr, f);
        let a = 10f64.powf(g / 40.0);
        let k = 2.0 * a.sqrt() * (s / 2.0 * 2f64.sqrt());
        Self::raw(
            a * ((a + 1.0) + (a - 1.0) * c + k),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - k),
            (a + 1.0) - (a - 1.0) * c + k,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - k,
        )
    }
    /// 계수만 교체 (상태 유지)
    pub fn coef(&mut self, o: Biquad) {
        let z = self.z;
        *self = o;
        self.z = z;
    }
    #[inline]
    pub fn tick(&mut self, ch: usize, x: f64) -> f64 {
        let z = &mut self.z[ch];
        let y = self.b0 * x + z[0];
        z[0] = self.b1 * x - self.a1 * y + z[1];
        z[1] = self.b2 * x - self.a2 * y;
        y
    }
    pub fn run(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            f[0] = self.tick(0, f[0] as f64) as f32;
            f[1] = self.tick(1, f[1] as f64) as f32;
        }
        // 비정규수(denormal)로 느려지는 것 방지
        for z in self.z.iter_mut().flatten() {
            if z.abs() < 1e-20 {
                *z = 0.0;
            }
        }
    }
}

// ---------- EQ ----------
#[derive(Clone)]
struct Eq {
    sr: f64,
    b: Vec<(Biquad, bool)>,
}
impl Eq {
    fn new(sr: f64, s: &FxSpec) -> Self {
        let mut e = Eq { sr, b: vec![(Biquad::peak(sr, 1000.0, 1.0, 0.0), false); 5] };
        e.set(s);
        e
    }
}
impl Fx for Eq {
    fn process(&mut self, b: &mut [Fr]) {
        for (q, on) in self.b.iter_mut() {
            if *on {
                q.run(b);
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let sr = self.sr;
        let g: Vec<f64> = (1..=5).map(|i| s.g(&format!("b{i}"), 0.0)).collect();
        let c = [
            Biquad::lowshelf(sr, 100.0, g[0]),
            Biquad::peak(sr, 300.0, 0.8, g[1]),
            Biquad::peak(sr, 1000.0, 0.8, g[2]),
            Biquad::peak(sr, 3500.0, 0.8, g[3]),
            Biquad::highshelf(sr, 9000.0, g[4]),
        ];
        for i in 0..5 {
            self.b[i].0.coef(c[i]);
            self.b[i].1 = g[i].abs() > 0.01;
        }
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 다이내믹 ----------
fn coef(ms: f64, sr: f64) -> f64 {
    (-1.0 / (ms.max(0.01) / 1000.0 * sr)).exp()
}

#[derive(Clone)]
struct Comp {
    sr: f64,
    thr: f64,
    ratio: f64,
    atk: f64,
    rel: f64,
    mk: f64,
    env: f64, // 줄이는 양(dB)
}
impl Fx for Comp {
    fn process(&mut self, b: &mut [Fr]) {
        const KNEE: f64 = 6.0;
        for f in b.iter_mut() {
            let x = f[0].abs().max(f[1].abs()) as f64;
            let l = 20.0 * (x + 1e-9).log10();
            let o = l - self.thr;
            let over = if o <= -KNEE / 2.0 {
                0.0
            } else if o >= KNEE / 2.0 {
                o
            } else {
                (o + KNEE / 2.0).powi(2) / (2.0 * KNEE)
            };
            let want = over * (1.0 - 1.0 / self.ratio);
            let c = if want > self.env { self.atk } else { self.rel };
            self.env = want + (self.env - want) * c;
            let g = (10f64.powf((self.mk - self.env) / 20.0)) as f32;
            f[0] *= g;
            f[1] *= g;
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.thr = s.g("thr", -20.0);
        self.ratio = s.g("ratio", 3.0).max(1.0);
        self.atk = coef(s.g("atk", 10.0), self.sr);
        self.rel = coef(s.g("rel", 150.0), self.sr);
        self.mk = s.g("gain", 4.0);
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

#[derive(Clone)]
struct Gate {
    sr: f64,
    thr: f64,
    hold: usize,
    atk: f64,
    rel: f64,
    env: f64,
    envc: f64,
    left: usize,
    g: f64,
}
impl Fx for Gate {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            let x = f[0].abs().max(f[1].abs()) as f64;
            self.env = x.max(self.env * self.envc);
            if self.env > self.thr {
                self.left = self.hold;
            } else if self.left > 0 {
                self.left -= 1;
            }
            let (t, c) = if self.left > 0 { (1.0, self.atk) } else { (0.0, self.rel) };
            self.g = t + (self.g - t) * c;
            f[0] *= self.g as f32;
            f[1] *= self.g as f32;
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.thr = db(s.g("thr", -45.0));
        self.hold = (s.g("hold", 80.0) / 1000.0 * self.sr) as usize;
        self.atk = coef(1.0, self.sr);
        self.rel = coef(s.g("rel", 100.0) / 3.0, self.sr);
        self.envc = coef(10.0, self.sr);
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

/// 치찰음(ㅅ, ㅆ, ㅊ) 줄이기: 고음 대역만 따로 압축
#[derive(Clone)]
struct DeEss {
    sr: f64,
    hp: Biquad,
    amt: f64,
    thr: f64,
    fast: f64,
    env: f64,
    ec: (f64, f64),
}
impl Fx for DeEss {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            let h = [self.hp.tick(0, f[0] as f64), self.hp.tick(1, f[1] as f64)];
            let hi = h[0].abs().max(h[1].abs());
            let c = if hi > self.env { self.ec.0 } else { self.ec.1 };
            self.env = hi + (self.env - hi) * c;
            let over = (20.0 * (self.env + 1e-9).log10() - self.thr).max(0.0);
            let cut = db(-(over * 0.8).min(self.amt));
            self.fast = cut + (self.fast - cut) * 0.9;
            for ch in 0..2 {
                f[ch] = (f[ch] as f64 - h[ch] * (1.0 - self.fast)) as f32;
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.hp.coef(Biquad::highpass(self.sr, s.g("freq", 5500.0), 0.7));
        self.amt = s.g("amt", 10.0);
        self.thr = s.g("thr", -34.0);
        self.ec = (coef(0.5, self.sr), coef(40.0, self.sr));
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

/// 타격감: 빠른/느린 엔벨로프의 차이로 어택과 여운의 크기를 조절
#[derive(Clone)]
struct Punch {
    sr: f64,
    a: f64,
    s: f64,
    e: [f64; 4],
    c: [f64; 6],
    g: f64,
}
impl Fx for Punch {
    fn process(&mut self, b: &mut [Fr]) {
        let c = self.c;
        for f in b.iter_mut() {
            let x = f[0].abs().max(f[1].abs()) as f64 + 1e-6;
            let up = |e: f64, a: f64, r: f64| x + (e - x) * if x > e { a } else { r };
            self.e[0] = up(self.e[0], c[0], c[1]); // 빠른 어택
            self.e[1] = up(self.e[1], c[2], c[1]); // 느린 어택
            self.e[2] = up(self.e[2], c[0], c[3]); // 느린 릴리스
            self.e[3] = up(self.e[3], c[0], c[4]); // 빠른 릴리스
            let atk = (20.0 * (self.e[0] / self.e[1]).log10()).clamp(0.0, 24.0);
            let sus = (20.0 * (self.e[2] / self.e[3]).log10()).clamp(0.0, 24.0);
            let want = (atk * self.a + sus * self.s).clamp(-30.0, 18.0);
            self.g = want + (self.g - want) * c[5];
            let g = db(self.g) as f32;
            f[0] *= g;
            f[1] *= g;
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.a = s.g("atk", 50.0) / 100.0;
        self.s = s.g("sus", 0.0) / 100.0;
        let k = |ms| coef(ms, self.sr);
        self.c = [k(0.5), k(60.0), k(20.0), k(400.0), k(60.0), k(0.5)];
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

/// 저음 보강: 저음 셸프 + 저음 배음(작은 스피커에서도 느껴지게)
#[derive(Clone)]
struct Bass {
    sr: f64,
    sh: Biquad,
    lp: Biquad,
    lp2: Biquad,
    hp: Biquad,
    h: f64,
}
impl Fx for Bass {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            for ch in 0..2 {
                let x = f[ch] as f64;
                let low = self.lp.tick(ch, x);
                let mut o = self.sh.tick(ch, x);
                if self.h > 0.0 {
                    let d = low * 4.0;
                    let harm = (d + 0.35).tanh() - 0.3363755; // 비대칭 → 짝수 배음
                    o += self.lp2.tick(ch, self.hp.tick(ch, harm)) * self.h * 0.5;
                }
                f[ch] = o as f32;
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let f = s.g("freq", 90.0);
        self.sh.coef(Biquad::lowshelf(self.sr, f, s.g("amt", 6.0)));
        self.lp.coef(Biquad::lowpass(self.sr, f * 1.2, 0.7));
        self.lp2.coef(Biquad::lowpass(self.sr, f * 6.0, 0.7));
        self.hp.coef(Biquad::highpass(self.sr, f, 0.7));
        self.h = s.g("harm", 30.0) / 100.0;
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 지연선 ----------
#[derive(Clone)]
struct Delay {
    b: Vec<f32>,
    w: usize,
}
impl Delay {
    fn new(n: usize) -> Self {
        Delay { b: vec![0.0; n.max(4).next_power_of_two()], w: 0 }
    }
    #[inline]
    fn push(&mut self, x: f32) {
        let m = self.b.len() - 1;
        self.b[self.w & m] = if x.abs() < 1e-18 { 0.0 } else { x };
        self.w = self.w.wrapping_add(1);
    }
    /// d=1 → 방금 넣은 바로 그 샘플
    #[inline]
    fn at(&self, d: usize) -> f32 {
        let m = self.b.len() - 1;
        self.b[self.w.wrapping_sub(d.clamp(1, m)) & m]
    }
    #[inline]
    fn lerp(&self, d: f64) -> f32 {
        let i = d.floor();
        let t = (d - i) as f32;
        let i = i as usize;
        self.at(i) * (1.0 - t) + self.at(i + 1) * t
    }
}

fn mix_gains(mix: f64) -> (f32, f32) {
    let m = (mix / 100.0).clamp(0.0, 1.0);
    ((2.0 * (1.0 - m)).min(1.0) as f32, (2.0 * m).min(1.0) as f32)
}

// ---------- 리버브 (8라인 FDN) ----------
#[derive(Clone)]
struct Reverb {
    sr: f64,
    pre: [Delay; 2],
    pre_n: usize,
    ap: Vec<(Delay, usize)>,
    lines: Vec<Delay>,
    len: [f64; 8],
    cur: [f64; 8],
    fb: [f32; 8],
    lp: [f32; 8],
    damp: f32,
    hp: Biquad,
    dry: f32,
    wet: f32,
    ph: f64,
}
impl Reverb {
    fn new(sr: f64, s: &FxSpec) -> Self {
        let ap = [4.77, 3.59, 12.73, 9.31, 4.31, 3.17, 11.93, 8.77]
            .iter()
            .map(|ms| {
                let n = (ms / 1000.0 * sr) as usize + 1;
                (Delay::new(n + 4), n)
            })
            .collect();
        let mut r = Reverb {
            sr,
            pre: [Delay::new((0.25 * sr) as usize), Delay::new((0.25 * sr) as usize)],
            pre_n: 1,
            ap,
            lines: (0..8).map(|_| Delay::new((0.2 * sr) as usize)).collect(),
            len: [0.0; 8],
            cur: [0.0; 8],
            fb: [0.0; 8],
            lp: [0.0; 8],
            damp: 0.0,
            hp: Biquad::highpass(sr, 80.0, 0.7),
            dry: 1.0,
            wet: 0.5,
            ph: 0.0,
        };
        r.set(s);
        r.cur = r.len;
        r
    }
}
impl Fx for Reverb {
    fn process(&mut self, b: &mut [Fr]) {
        let dph = 2.0 * PI * 0.5 / self.sr;
        for f in b.iter_mut() {
            self.pre[0].push(f[0]);
            self.pre[1].push(f[1]);
            let mut x = [self.pre[0].at(self.pre_n), self.pre[1].at(self.pre_n)];
            x[0] = self.hp.tick(0, x[0] as f64) as f32;
            x[1] = self.hp.tick(1, x[1] as f64) as f32;
            for ch in 0..2 {
                for k in 0..4 {
                    let (d, n) = &mut self.ap[ch * 4 + k];
                    let z = d.at(*n);
                    let v = x[ch] - 0.62 * z;
                    d.push(v);
                    x[ch] = z + 0.62 * v;
                }
            }
            self.ph += dph;
            if self.ph > 2.0 * PI {
                self.ph -= 2.0 * PI;
            }
            let m = self.ph.sin() * 6.0;
            let mut o = [0f32; 8];
            for i in 0..8 {
                self.cur[i] += (self.len[i] - self.cur[i]) * 0.0005;
                let d = self.cur[i] + if i % 2 == 0 { m } else { -m };
                let z = self.lines[i].lerp(d);
                self.lp[i] = z + (self.lp[i] - z) * self.damp;
                o[i] = self.lp[i] * self.fb[i];
            }
            // 하우스홀더 행렬: 에너지를 보존하며 고르게 섞음
            let s: f32 = o.iter().sum::<f32>() * 0.25;
            for i in 0..8 {
                self.lines[i].push(x[i & 1] + o[i] - s);
            }
            let l = o[0] - o[2] + o[4] - o[6];
            let r = o[1] - o[3] + o[5] - o[7];
            f[0] = f[0] * self.dry + l * self.wet * 0.42;
            f[1] = f[1] * self.dry + r * self.wet * 0.42;
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let size = 0.35 + s.g("size", 50.0) / 100.0 * 1.15;
        let decay = s.g("decay", 1.8).max(0.1);
        const MS: [f64; 8] = [31.71, 37.11, 40.23, 44.14, 49.73, 53.57, 59.81, 64.39];
        for i in 0..8 {
            let ms = MS[i] * size;
            self.len[i] = (ms / 1000.0 * self.sr).clamp(16.0, 0.19 * self.sr);
            self.fb[i] = 10f64.powf(-3.0 * ms / 1000.0 / decay) as f32;
        }
        let fc = 18000.0 * (1.0 - s.g("damp", 45.0) / 100.0).powf(1.6) + 900.0;
        self.damp = (-2.0 * PI * fc / self.sr).exp() as f32;
        self.pre_n = (s.g("pre", 10.0) / 1000.0 * self.sr).max(1.0) as usize;
        self.hp.coef(Biquad::highpass(self.sr, 80.0, 0.7));
        (self.dry, self.wet) = mix_gains(s.g("mix", 25.0));
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 에코 ----------
#[derive(Clone)]
struct Echo {
    sr: f64,
    d: [Delay; 2],
    n: f64,
    cur: f64,
    fb: f32,
    lp: [f32; 2],
    a: f32,
    ping: bool,
    dry: f32,
    wet: f32,
}
impl Echo {
    fn new(sr: f64, s: &FxSpec) -> Self {
        let n = (2.1 * sr) as usize;
        let mut e = Echo {
            sr,
            d: [Delay::new(n), Delay::new(n)],
            n: 1.0,
            cur: 1.0,
            fb: 0.0,
            lp: [0.0; 2],
            a: 0.0,
            ping: false,
            dry: 1.0,
            wet: 0.5,
        };
        e.set(s);
        e.cur = e.n;
        e
    }
}
impl Fx for Echo {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            self.cur += (self.n - self.cur) * 0.0004;
            let mut z = [self.d[0].lerp(self.cur), self.d[1].lerp(self.cur)];
            for ch in 0..2 {
                self.lp[ch] = z[ch] + (self.lp[ch] - z[ch]) * self.a;
                z[ch] = self.lp[ch];
            }
            if self.ping {
                let m = (f[0] + f[1]) * 0.5;
                self.d[0].push(m + z[1] * self.fb);
                self.d[1].push(z[0]);
            } else {
                self.d[0].push(f[0] + z[0] * self.fb);
                self.d[1].push(f[1] + z[1] * self.fb);
            }
            f[0] = f[0] * self.dry + z[0] * self.wet;
            f[1] = f[1] * self.dry + z[1] * self.wet;
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.n = (s.g("time", 300.0) / 1000.0 * self.sr).clamp(2.0, 2.0 * self.sr);
        self.fb = (s.g("fb", 40.0) / 100.0).clamp(0.0, 0.95) as f32;
        let fc = 600.0 * 30f64.powf(s.g("tone", 70.0) / 100.0);
        self.a = (-2.0 * PI * fc / self.sr).exp() as f32;
        self.ping = s.g("ping", 0.0) > 0.5;
        (self.dry, self.wet) = mix_gains(s.g("mix", 30.0));
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 변조 지연: 코러스 / 플랜저 / 비브라토 ----------
#[derive(Clone, Copy, PartialEq)]
enum ModKind {
    Chorus,
    Flanger,
    Vibrato,
}
#[derive(Clone)]
struct ModDelay {
    k: ModKind,
    sr: f64,
    d: [Delay; 2],
    ph: f64,
    dph: f64,
    base: f64,
    dep: f64,
    fb: f32,
    last: [f32; 2],
    dry: f32,
    wet: f32,
}
impl ModDelay {
    fn new(k: ModKind, sr: f64, s: &FxSpec) -> Self {
        let n = (0.08 * sr) as usize;
        let mut m = ModDelay {
            k,
            sr,
            d: [Delay::new(n), Delay::new(n)],
            ph: 0.0,
            dph: 0.0,
            base: 1.0,
            dep: 0.0,
            fb: 0.0,
            last: [0.0; 2],
            dry: 1.0,
            wet: 1.0,
        };
        m.set(s);
        m
    }
}
impl Fx for ModDelay {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            self.ph = (self.ph + self.dph) % (2.0 * PI);
            for ch in 0..2 {
                self.d[ch].push(f[ch] + self.last[ch] * self.fb);
                let off = if ch == 1 && self.k != ModKind::Vibrato { PI / 2.0 } else { 0.0 };
                let l = |p: f64| self.base + self.dep * (0.5 + 0.5 * (self.ph + off + p).sin());
                let z = if self.k == ModKind::Chorus {
                    (self.d[ch].lerp(l(0.0)) + self.d[ch].lerp(l(2.1) * 1.27) + self.d[ch].lerp(l(4.2) * 1.53)) * 0.6
                } else {
                    self.d[ch].lerp(l(0.0))
                };
                self.last[ch] = z;
                f[ch] = f[ch] * self.dry + z * self.wet;
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let ms = self.sr / 1000.0;
        let dep = s.g("depth", 50.0) / 100.0;
        let rate = match self.k {
            ModKind::Chorus => {
                self.base = 9.0 * ms;
                self.dep = dep * 9.0 * ms;
                self.fb = 0.0;
                (self.dry, self.wet) = mix_gains(s.g("mix", 40.0));
                s.g("rate", 0.8)
            }
            ModKind::Flanger => {
                self.base = 0.4 * ms + 1.0;
                self.dep = dep * 6.0 * ms;
                self.fb = (s.g("fb", 50.0) / 100.0).clamp(-0.95, 0.95) as f32;
                (self.dry, self.wet) = mix_gains(s.g("mix", 50.0));
                s.g("rate", 0.3)
            }
            ModKind::Vibrato => {
                let r = s.g("rate", 5.0);
                // 깊이 = 음높이 변화 폭(최대 ±2반음)
                let cents = dep * 200.0;
                let dev = 2f64.powf(cents / 1200.0) - 1.0;
                self.base = 2.0;
                self.dep = (2.0 * dev * self.sr / (2.0 * PI * r.max(0.1))).min(60.0 * ms);
                self.fb = 0.0;
                (self.dry, self.wet) = (0.0, 1.0);
                r
            }
        };
        self.dph = 2.0 * PI * rate / self.sr;
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 페이저 ----------
#[derive(Clone)]
struct Phaser {
    sr: f64,
    z: [[f64; 6]; 2],
    last: [f64; 2],
    ph: f64,
    dph: f64,
    dep: f64,
    fb: f64,
    dry: f32,
    wet: f32,
}
impl Fx for Phaser {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            self.ph = (self.ph + self.dph) % (2.0 * PI);
            for ch in 0..2 {
                let l = 0.5 + 0.5 * (self.ph + ch as f64 * PI / 2.0).sin() * self.dep;
                let fc = (200.0 * 20f64.powf(l)).min(self.sr * 0.45);
                let t = (PI * fc / self.sr).tan();
                let a = (t - 1.0) / (t + 1.0);
                let mut x = f[ch] as f64 + self.last[ch] * self.fb;
                for z in self.z[ch].iter_mut() {
                    let y = a * x + *z;
                    *z = x - a * y;
                    if z.abs() < 1e-20 {
                        *z = 0.0;
                    }
                    x = y;
                }
                self.last[ch] = x;
                f[ch] = f[ch] * self.dry + x as f32 * self.wet;
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.dph = 2.0 * PI * s.g("rate", 0.4) / self.sr;
        self.dep = s.g("depth", 80.0) / 100.0;
        self.fb = (s.g("fb", 40.0) / 100.0).clamp(0.0, 0.92);
        (self.dry, self.wet) = mix_gains(s.g("mix", 50.0));
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 스테레오 / 떨림 / 링모드 ----------
#[derive(Clone)]
struct Stereo {
    w: f32,
    l: f32,
    r: f32,
}
impl Fx for Stereo {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            let m = (f[0] + f[1]) * 0.5;
            let s = (f[0] - f[1]) * 0.5 * self.w;
            f[0] = (m + s) * self.l;
            f[1] = (m - s) * self.r;
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.w = (s.g("width", 100.0) / 100.0) as f32;
        let p = (s.g("pan", 0.0) / 100.0).clamp(-1.0, 1.0) as f32;
        self.l = (1.0 - p).min(1.0);
        self.r = (1.0 + p).min(1.0);
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum AmKind {
    Trem,
    Pan,
    Ring,
}
#[derive(Clone)]
struct Am {
    k: AmKind,
    sr: f64,
    ph: f64,
    dph: f64,
    dep: f64,
    wave: u8,
    cur: f64,
    sm: f64,
    dry: f32,
    wet: f32,
}
impl Am {
    fn new(k: AmKind, sr: f64, s: &FxSpec) -> Self {
        let mut a = Am { k, sr, ph: 0.0, dph: 0.0, dep: 0.0, wave: 0, cur: 0.0, sm: 0.0, dry: 0.0, wet: 1.0 };
        a.set(s);
        a
    }
}
impl Fx for Am {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            self.ph = (self.ph + self.dph) % (2.0 * PI);
            let s = self.ph.sin();
            match self.k {
                AmKind::Trem => {
                    let t = self.ph / (2.0 * PI);
                    // 얼마나 줄일지 0~1
                    let x = match self.wave {
                        0 => 0.5 - 0.5 * self.ph.cos(),
                        1 => 1.0 - (2.0 * t - 1.0).abs(),
                        2 => 1.0 - t, // 점점 커지다 뚝
                        3 => t,       // 점점 작아지다 확
                        _ => (t >= 0.5) as u8 as f64,
                    };
                    // 갑자기 바뀌는 모양에서 '틱' 소리가 나지 않게
                    self.cur = if self.wave < 2 { x } else { x + (self.cur - x) * self.sm };
                    let g = (1.0 - self.dep * self.cur) as f32;
                    f[0] *= g;
                    f[1] *= g;
                }
                AmKind::Pan => {
                    let m = (f[0] + f[1]) * 0.5;
                    let p = (s * self.dep + 1.0) * PI / 4.0;
                    let k = self.dep as f32;
                    let q = std::f64::consts::SQRT_2;
                    // 깊이가 클수록 모노로 모아서 좌우로 이동
                    f[0] = (f[0] * (1.0 - k) + m * k) * (p.cos() * q) as f32;
                    f[1] = (f[1] * (1.0 - k) + m * k) * (p.sin() * q) as f32;
                }
                AmKind::Ring => {
                    f[0] = f[0] * self.dry + f[0] * s as f32 * self.wet;
                    f[1] = f[1] * self.dry + f[1] * s as f32 * self.wet;
                }
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let rate = match self.k {
            AmKind::Trem => s.g("rate", 5.0),
            AmKind::Pan => s.g("rate", 0.2),
            AmKind::Ring => s.g("freq", 60.0),
        };
        self.dph = 2.0 * PI * rate / self.sr;
        self.dep = s.g("depth", 80.0) / 100.0;
        self.wave = s.g("wave", 0.0) as u8;
        self.sm = coef(0.7, self.sr);
        (self.dry, self.wet) = mix_gains(s.g("mix", 70.0));
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 디스토션 (4배 오버샘플링) ----------
#[derive(Clone)]
struct Dist {
    sr: f64,
    up: [Biquad; 2],
    dn: [Biquad; 2],
    tone: Biquad,
    dc: Biquad,
    k: u8,
    g: f64,
    out: f64,
    dry: f32,
    wet: f32,
}
impl Fx for Dist {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            for ch in 0..2 {
                let x = f[ch] as f64;
                let mut y = 0.0;
                for i in 0..4 {
                    let u = if i == 0 { x * 4.0 } else { 0.0 };
                    let u = self.up[0].tick(ch, u);
                    let u = self.up[1].tick(ch, u) * self.g;
                    let v = match self.k {
                        0 => u.tanh(),
                        1 => u.clamp(-1.0, 1.0),
                        2 => (u * 1.2).sin() * 0.6 + (u * 0.6 + 0.15).tanh() * 0.5, // 퍼즈(접힘)
                        3 => u / (1.0 + u.abs()),                                  // 오버드라이브 약 · 중 · 강
                        4 => (1.0 - (-u.abs()).exp()).copysign(u),
                        5 => (u * 3.0).atan() * 2.0 / PI,
                        6 => {
                            let v = u.clamp(-1.0, 1.0); // 홀수 배음
                            1.5 * v - 0.5 * v * v * v
                        }
                        7 => {
                            let v = u.tanh(); // 짝수 배음
                            (v + 0.6 * v * v) / 1.6
                        }
                        8 => (u.abs().min(1.0) * PI / 2.0).sin().powi(2).copysign(u), // 작은 소리는 더 작게, 큰 소리는 눌러서
                        9 => u.abs().min(1.0).sqrt().copysign(u),                     // 작은 소리 끌어올리기
                        10 => u.abs().min(1.0) * 2.0,                                 // 정류 (직류는 아래에서 빠짐)
                        _ => {
                            let v = u.clamp(-1.0, 1.0); // 넘친 만큼을 조금 남기는 하드 리미터
                            v * 0.8 + 0.2 * (u - v).tanh()
                        }
                    };
                    let v = self.dn[0].tick(ch, v);
                    y = self.dn[1].tick(ch, v);
                }
                let y = self.tone.tick(ch, self.dc.tick(ch, y)) * self.out;
                f[ch] = f[ch] * self.dry + y as f32 * self.wet;
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let hi = self.sr * 4.0;
        for (i, q) in [0.5412, 1.3066].into_iter().enumerate() {
            self.up[i].coef(Biquad::lowpass(hi, self.sr * 0.42, q));
            self.dn[i].coef(Biquad::lowpass(hi, self.sr * 0.42, q));
        }
        self.tone.coef(Biquad::lowpass(self.sr, s.g("tone", 8000.0), 0.7));
        self.dc.coef(Biquad::highpass(self.sr, 15.0, 0.7));
        let d = s.g("drive", 18.0);
        self.k = s.g("type", 0.0) as u8;
        self.g = db(d);
        self.out = db(-d * 0.35) * db(s.g("out", 0.0));
        (self.dry, self.wet) = mix_gains(s.g("mix", 100.0));
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 비트크러셔 ----------
#[derive(Clone)]
struct Crush {
    sr: f64,
    q: f64,
    step: f64,
    ph: f64,
    held: Fr,
    dry: f32,
    wet: f32,
}
impl Fx for Crush {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            self.ph += self.step;
            if self.ph >= 1.0 {
                self.ph -= self.ph.floor();
                self.held = [0, 1].map(|c| ((f[c] as f64 * self.q).round() / self.q) as f32);
            }
            f[0] = f[0] * self.dry + self.held[0] * self.wet;
            f[1] = f[1] * self.dry + self.held[1] * self.wet;
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.q = 2f64.powf(s.g("bits", 6.0).clamp(1.0, 16.0) - 1.0);
        self.step = (s.g("rate", 11025.0) / self.sr).clamp(0.001, 1.0);
        (self.dry, self.wet) = mix_gains(s.g("mix", 100.0));
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- FFT / 잡음 제거 ----------
pub const NR_N: usize = 2048;

/// 제자리 복소 FFT (길이는 2의 거듭제곱). inv면 역변환(정규화 포함)
pub fn fft(re: &mut [f64], im: &mut [f64], inv: bool) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let a = 2.0 * PI / len as f64 * if inv { 1.0 } else { -1.0 };
        let (wr, wi) = (a.cos(), a.sin());
        for s in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0, 0.0);
            for k in 0..len / 2 {
                let (p, q) = (s + k, s + k + len / 2);
                let tr = re[q] * cr - im[q] * ci;
                let ti = re[q] * ci + im[q] * cr;
                re[q] = re[p] - tr;
                im[q] = im[p] - ti;
                re[p] += tr;
                im[p] += ti;
                let t = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = t;
            }
        }
        len <<= 1;
    }
    if inv {
        let k = 1.0 / n as f64;
        re.iter_mut().for_each(|v| *v *= k);
        im.iter_mut().for_each(|v| *v *= k);
    }
}

fn nr_window() -> Vec<f64> {
    (0..NR_N).map(|i| (PI * (i as f64 + 0.5) / NR_N as f64).sin()).collect()
}

/// 잡음 프로필(주파수별 평균 세기) 추정.
/// auto면 가장 조용한 순간들(하위 15%)만, 아니면 받은 구간 전체를 잡음으로 봄
pub fn noise_profile(x: &[Fr], auto: bool) -> Vec<f32> {
    let win = nr_window();
    let bins = NR_N / 2 + 1;
    let mut frames: Vec<Vec<f32>> = Vec::new();
    let hop = (x.len() / 1500).max(NR_N / 2);
    let mut at = 0;
    let (mut re, mut im) = (vec![0f64; NR_N], vec![0f64; NR_N]);
    while at + NR_N <= x.len() {
        for i in 0..NR_N {
            re[i] = x[at + i][0] as f64 * win[i];
            im[i] = x[at + i][1] as f64 * win[i];
        }
        at += hop;
        if re.iter().chain(im.iter()).map(|v| v * v).sum::<f64>() < 1e-9 {
            continue; // 완전한 무음은 제외
        }
        fft(&mut re, &mut im, false);
        frames.push(
            (0..bins)
                .map(|k| {
                    let m = (NR_N - k) % NR_N;
                    ((re[k] * re[k] + im[k] * im[k] + re[m] * re[m] + im[m] * im[m]) * 0.5) as f32
                })
                .collect(),
        );
    }
    if frames.is_empty() {
        return vec![0.0; bins];
    }
    if auto {
        frames.sort_by(|a, b| a.iter().sum::<f32>().total_cmp(&b.iter().sum::<f32>()));
        frames.truncate((frames.len() * 15 / 100).max(3));
    }
    (0..bins).map(|k| frames.iter().map(|f| f[k]).sum::<f32>() / frames.len() as f32).collect()
}

#[derive(Clone)]
struct Denoise {
    noise: Vec<f32>,
    win: Vec<f64>,
    inb: Vec<Fr>,
    ola: Vec<Fr>,
    pos: usize,
    prev: Vec<f32>, // 앞 프레임에서 추정한 신호대잡음비
    floor: f32,
    beta: f32,
}
impl Denoise {
    const HOP: usize = NR_N / 4;
    fn new(noise: Vec<f32>, s: &FxSpec) -> Self {
        let mut d = Denoise {
            noise,
            win: nr_window(),
            inb: vec![[0.0; 2]; NR_N],
            ola: vec![[0.0; 2]; NR_N],
            pos: 0,
            prev: vec![0.0; NR_N / 2 + 1],
            floor: 0.1,
            beta: 1.5,
        };
        d.set(s);
        d
    }
    fn frame(&mut self) {
        let n = NR_N;
        let (mut re, mut im) = (vec![0f64; n], vec![0f64; n]);
        for i in 0..n {
            re[i] = self.inb[i][0] as f64 * self.win[i];
            im[i] = self.inb[i][1] as f64 * self.win[i];
        }
        fft(&mut re, &mut im, false);
        let half = n / 2;
        // 앞 프레임의 결과를 반영한 위너 필터(decision-directed)
        // → 잡음이 깜빡이며 남는 '물방울' 소리(musical noise)가 거의 없음
        let mut t = vec![0f32; half + 1];
        for k in 0..=half {
            let m = (n - k) % n;
            let p = ((re[k] * re[k] + im[k] * im[k] + re[m] * re[m] + im[m] * im[m]) * 0.5) as f32;
            let snr = p / (self.beta * self.noise[k] + 1e-12);
            let xi = 0.94 * self.prev[k] + 0.06 * (snr - 1.0).max(0.0);
            let g = xi / (1.0 + xi);
            self.prev[k] = (g * g * snr).min(1e6);
            t[k] = g.max(self.floor);
        }
        for k in 0..n {
            let g = t[if k <= half { k } else { n - k }] as f64;
            re[k] *= g;
            im[k] *= g;
        }
        fft(&mut re, &mut im, true);
        for i in 0..n {
            self.ola[i][0] += (re[i] * self.win[i] * 0.5) as f32;
            self.ola[i][1] += (im[i] * self.win[i] * 0.5) as f32;
        }
    }
}
impl Fx for Denoise {
    // 입력은 inb 뒤쪽에 쌓고, HOP마다 한 프레임 처리. 지연 = N
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            let x = *f;
            *f = self.ola[self.pos];
            self.inb[NR_N - Self::HOP + self.pos] = x;
            self.pos += 1;
            if self.pos == Self::HOP {
                self.pos = 0;
                self.ola.copy_within(Self::HOP.., 0);
                for v in &mut self.ola[NR_N - Self::HOP..] {
                    *v = [0.0; 2];
                }
                self.frame();
                self.inb.copy_within(Self::HOP.., 0);
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.floor = db(-s.g("amt", 18.0)) as f32;
        self.beta = (0.5 + s.g("sens", 50.0) / 100.0 * 3.0) as f32;
    }
    fn latency(&self) -> usize {
        NR_N
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 룩어헤드 리미터 (마지막 단계에서 찌그러짐 방지) ----------
#[derive(Clone)]
pub struct Limiter {
    ceil: f32,
    n: usize,
    d: Vec<Fr>,
    pos: usize,
    want: std::collections::VecDeque<(u64, f32)>,
    t: u64,
    rel: f32,
    env: f32,
    avg: Vec<f32>,
    sum: f64,
}
impl Limiter {
    pub fn new(sr: f64, ceil: f64) -> Self {
        let n = ((0.004 * sr) as usize).max(8);
        Limiter {
            ceil: ceil as f32,
            n,
            d: vec![[0.0; 2]; n],
            pos: 0,
            want: Default::default(),
            t: 0,
            rel: 1.0 - coef(80.0, sr) as f32,
            env: 1.0,
            avg: vec![1.0; n],
            sum: n as f64,
        }
    }
    pub fn latency(&self) -> usize {
        self.n
    }
    pub fn process(&mut self, b: &mut [Fr]) {
        let c = self.ceil;
        self.run(b, |p| if p > c { c / p } else { 1.0 });
    }
    /// gain: 순간 크기 → 곱할 배율
    fn run(&mut self, b: &mut [Fr], gain: impl Fn(f32) -> f32) {
        for f in b.iter_mut() {
            let w = gain(f[0].abs().max(f[1].abs()));
            while self.want.back().is_some_and(|x| x.1 >= w) {
                self.want.pop_back();
            }
            self.want.push_back((self.t, w));
            if self.want.front().unwrap().0 + self.n as u64 <= self.t {
                self.want.pop_front();
            }
            self.t += 1;
            let m = self.want.front().unwrap().1;
            self.env = if m < self.env { m } else { self.env + (m - self.env) * self.rel };
            self.sum += self.env as f64 - self.avg[self.pos] as f64;
            self.avg[self.pos] = self.env;
            let g = (self.sum / self.n as f64) as f32;
            let out = self.d[self.pos];
            self.d[self.pos] = *f;
            self.pos = (self.pos + 1) % self.n;
            *f = [0, 1].map(|c| (out[c] * g).clamp(-self.ceil, self.ceil));
        }
    }
}

// ---------- 라우드니스 (ITU-R BS.1770, 모노/스테레오) ----------
pub struct Loudness {
    pre: Biquad,
    rlb: Biquad,
    hop: usize,
    n: usize,
    acc: f64,
    hops: Vec<f64>,
    pub peak: f32,
    frames: u64,
    total: f64,
}
impl Loudness {
    pub fn new(sr: f64) -> Self {
        // 규격의 48k 계수를 임의의 샘플레이트로 옮긴 식
        let (g, q, f0) = (3.999843853973347, 0.7071752369554196, 1681.974450955533);
        let k = (PI * f0 / sr).tan();
        let vh = 10f64.powf(g / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let a0 = 1.0 + k / q + k * k;
        let pre = Biquad::raw(
            (vh + vb * k / q + k * k) / a0,
            2.0 * (k * k - vh) / a0,
            (vh - vb * k / q + k * k) / a0,
            1.0,
            2.0 * (k * k - 1.0) / a0,
            (1.0 - k / q + k * k) / a0,
        );
        let (q, f0) = (0.5003270373238773, 38.13547087602444);
        let k = (PI * f0 / sr).tan();
        let a0 = 1.0 + k / q + k * k;
        let rlb = Biquad::raw(1.0, -2.0, 1.0, 1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0);
        Loudness { pre, rlb, hop: (sr * 0.1) as usize, n: 0, acc: 0.0, hops: vec![], peak: 0.0, frames: 0, total: 0.0 }
    }
    pub fn add(&mut self, b: &[Fr]) {
        for f in b {
            self.peak = self.peak.max(f[0].abs()).max(f[1].abs());
            for c in 0..2 {
                let y = self.rlb.tick(c, self.pre.tick(c, f[c] as f64));
                self.acc += y * y;
                self.total += y * y;
            }
            self.n += 1;
            if self.n == self.hop {
                self.hops.push(self.acc / self.hop as f64);
                self.acc = 0.0;
                self.n = 0;
            }
        }
        self.frames += b.len() as u64;
    }
    pub fn lufs(&self) -> f64 {
        let l = |p: f64| -0.691 + 10.0 * (p + 1e-15).log10();
        if self.hops.len() < 4 {
            return l(self.total / self.frames.max(1) as f64); // 짧은 효과음: 전체 평균
        }
        let bl: Vec<f64> = self.hops.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
        let mean = |thr: f64| {
            let v: Vec<f64> = bl.iter().copied().filter(|p| l(*p) > thr).collect();
            if v.is_empty() {
                None
            } else {
                Some(v.iter().sum::<f64>() / v.len() as f64)
            }
        };
        match mean(-70.0) {
            Some(m) => mean(l(m) - 10.0).map(l).unwrap_or(-70.0),
            None => -70.0,
        }
    }
}

// ---------- 만들기 ----------
/// seen: 미리 잰 값 (잡음 프로필, 평균, 최대 크기)
pub fn build(s: &FxSpec, sr: f64, seen: Option<Vec<f32>>) -> Option<Box<dyn Fx>> {
    use extra::*;
    let q = Biquad::lowpass(sr, 1000.0, 0.7);
    let mut f: Box<dyn Fx> = match s.t.as_str() {
        "eq" => Box::new(Eq::new(sr, s)),
        "filter" => Box::new(Bank::new(BankKind::Filter, sr)),
        "classic" => Box::new(Bank::new(BankKind::Classic, sr)),
        "notch" => Box::new(Bank::new(BankKind::Notch, sr)),
        "geq" => Box::new(Bank::new(BankKind::Geq, sr)),
        "shelf" => Box::new(Bank::new(BankKind::Shelf, sr)),
        "curve" => Box::new(Fir::new(sr, true)),
        "band" => Box::new(Fir::new(sr, false)),
        "invert" => Box::new(Invert::new()),
        "dc" => Box::new(Dc::new(seen.unwrap_or_default())),
        "limit" => Box::new(Limit::new(sr)),
        "wah" => Box::new(Wah::new(sr)),
        "vocoder" => Box::new(Vocoder::new(sr)),
        "vocal" => Box::new(Vocal::new(sr)),
        "delay" => Box::new(Echoes::new(sr)),
        "declick" => Box::new(Mend::new(sr, false, vec![])),
        "declip" => Box::new(Mend::new(sr, true, seen.unwrap_or(vec![1.0; 2]))),
        "comp" => Box::new(Comp { sr, thr: 0.0, ratio: 1.0, atk: 0.0, rel: 0.0, mk: 0.0, env: 0.0 }),
        "gate" => Box::new(Gate { sr, thr: 0.0, hold: 0, atk: 0.0, rel: 0.0, env: 0.0, envc: 0.0, left: 0, g: 0.0 }),
        "deess" => Box::new(DeEss { sr, hp: q, amt: 0.0, thr: 0.0, fast: 1.0, env: 0.0, ec: (0.0, 0.0) }),
        "punch" => Box::new(Punch { sr, a: 0.0, s: 0.0, e: [1e-6; 4], c: [0.0; 6], g: 0.0 }),
        "bass" => Box::new(Bass { sr, sh: q, lp: q, lp2: q, hp: q, h: 0.0 }),
        "denoise" => Box::new(Denoise::new(seen.unwrap_or_else(|| vec![0.0; NR_N / 2 + 1]), s)),
        "reverb" => Box::new(Reverb::new(sr, s)),
        "echo" => Box::new(Echo::new(sr, s)),
        "chorus" => Box::new(ModDelay::new(ModKind::Chorus, sr, s)),
        "flanger" => Box::new(ModDelay::new(ModKind::Flanger, sr, s)),
        "vibrato" => Box::new(ModDelay::new(ModKind::Vibrato, sr, s)),
        "phaser" => {
            Box::new(Phaser { sr, z: [[0.0; 6]; 2], last: [0.0; 2], ph: 0.0, dph: 0.0, dep: 0.0, fb: 0.0, dry: 1.0, wet: 1.0 })
        }
        "stereo" => Box::new(Stereo { w: 1.0, l: 1.0, r: 1.0 }),
        "tremolo" => Box::new(Am::new(AmKind::Trem, sr, s)),
        "autopan" => Box::new(Am::new(AmKind::Pan, sr, s)),
        "ring" => Box::new(Am::new(AmKind::Ring, sr, s)),
        "dist" => Box::new(Dist {
            sr,
            up: [q; 2],
            dn: [q; 2],
            tone: q,
            dc: q,
            k: 0,
            g: 1.0,
            out: 1.0,
            dry: 0.0,
            wet: 1.0,
        }),
        "crush" => Box::new(Crush { sr, q: 1.0, step: 1.0, ph: 1.0, held: [0.0; 2], dry: 0.0, wet: 1.0 }),
        _ => return None,
    };
    f.set(s);
    Some(f)
}
