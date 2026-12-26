// 효과 모음 2: 파형 반전, 리미터, 정밀 필터, 곡선 EQ, 와우, 보코더, 보컬 분리, 딜레이, 손상된 소리 복구
use super::*;

/// 출력이 늦어지는 효과인지 (재생 중에 넣고 빼면 처음부터 다시 만들어야 함)
pub fn is_late(t: &str) -> bool {
    matches!(t, "denoise" | "limit" | "curve" | "band" | "vocal" | "declick" | "declip")
}
/// 앞 단계까지의 소리를 미리 재 봐야 하는 효과인지
pub fn needs_look(t: &str) -> bool {
    matches!(t, "denoise" | "dc" | "declip")
}
/// 미리 재기: dc = 채널별 평균, declip = 채널별 최대 크기
pub fn look(t: &str, x: &[Fr]) -> Vec<f32> {
    let mut v = [0f64; 2];
    for f in x {
        for c in 0..2 {
            if t == "dc" {
                v[c] += f[c] as f64 / x.len() as f64;
            } else {
                v[c] = v[c].max(f[c].abs() as f64);
            }
        }
    }
    vec![v[0] as f32, v[1] as f32]
}

// ---------- 파형 반전 / DC 제거 ----------
#[derive(Clone)]
pub struct Invert(Fr);
impl Invert {
    pub fn new() -> Self {
        Invert([-1.0; 2])
    }
}
impl Fx for Invert {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            f[0] *= self.0[0];
            f[1] *= self.0[1];
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let k = s.g("ch", 0.0) as i32;
        self.0 = [if k != 2 { -1.0 } else { 1.0 }, if k != 1 { -1.0 } else { 1.0 }];
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}
#[derive(Clone)]
pub struct Dc(Fr);
impl Dc {
    pub fn new(v: Vec<f32>) -> Self {
        Dc(if v.len() == 2 { [v[0], v[1]] } else { [0.0; 2] })
    }
}
impl Fx for Dc {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            f[0] -= self.0[0];
            f[1] -= self.0[1];
        }
    }
    fn set(&mut self, _: &FxSpec) {}
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 리미터 ----------
#[derive(Clone)]
pub struct Limit {
    sr: f64,
    lim: Limiter,
    d: Vec<Fr>, // 깎기(클립) 방식도 같은 만큼 늦춰 둠
    pos: usize,
    kind: u8, // 0 부드러운 리미터, 1 단단한 리미터, 2 부드럽게 깎기, 3 단단하게 깎기
    g: f32,
    c: f32,
    out: f32,
}
/// 천장(1) 가까이에서 서서히 눌리는 곡선
fn soft(x: f32) -> f32 {
    if x <= 0.5 {
        x
    } else {
        0.5 + 0.5 * ((x - 0.5) * 2.0).tanh()
    }
}
impl Limit {
    pub fn new(sr: f64) -> Self {
        let lim = Limiter::new(sr, 1.0);
        let n = lim.latency();
        Limit { sr, lim, d: vec![[0.0; 2]; n], pos: 0, kind: 0, g: 1.0, c: 1.0, out: 1.0 }
    }
}
impl Fx for Limit {
    fn process(&mut self, b: &mut [Fr]) {
        let k = self.g / self.c;
        for f in b.iter_mut() {
            // 기준 음량이 1이 되게 맞춰서 처리
            let x = [f[0] * k, f[1] * k];
            let mut l = [x];
            if self.kind == 0 {
                self.lim.run(&mut l, |p| if p > 0.0 { soft(p) / p } else { 1.0 });
            } else {
                self.lim.process(&mut l);
            }
            let late = self.d[self.pos];
            self.d[self.pos] = x;
            self.pos = (self.pos + 1) % self.d.len();
            let y = match self.kind {
                0 | 1 => l[0],
                2 => late.map(|v| soft(v.abs()).copysign(v)),
                _ => late.map(|v| v.clamp(-1.0, 1.0)),
            };
            *f = [y[0] * self.out, y[1] * self.out];
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.kind = s.g("kind", 0.0) as u8;
        self.g = db(s.g("gain", 0.0)) as f32;
        self.c = db(s.g("thr", -3.0)) as f32;
        self.out = if s.g("mk", 0.0) > 0.5 { 0.9999 } else { self.c };
        self.lim.rel = 1.0 - coef(s.g("rel", 80.0), self.sr) as f32;
    }
    fn latency(&self) -> usize {
        self.d.len()
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 필터 설계: 버터워스 / 체비쇼프 1·2형 ----------
/// 아날로그 원형(차단 주파수 1)을 2차씩 묶어 디지털로 옮김. kind 0 버터워스, 1 체비쇼프 1형, 2 체비쇼프 2형
pub fn sections(kind: u8, high: bool, n: usize, sr: f64, f: f64, ripple: f64, att: f64) -> Vec<Biquad> {
    let k = (PI * f.clamp(5.0, sr * 0.49) / sr).tan();
    // s의 계수 [s², s¹, 1]
    let make = |mut num: [f64; 3], mut den: [f64; 3]| {
        if high {
            num.reverse(); // s → 1/s
            den.reverse();
        }
        let z = |c: [f64; 3]| {
            let (a, b) = (c[0] / (k * k), c[1] / k);
            [a + b + c[2], 2.0 * (c[2] - a), a - b + c[2]]
        };
        let (b, a) = (z(num), z(den));
        Biquad::raw(b[0], b[1], b[2], a[0], a[1], a[2])
    };
    let eps = match kind {
        1 => (10f64.powf(ripple / 10.0) - 1.0).sqrt(),
        2 => 1.0 / (10f64.powf(att / 10.0) - 1.0).sqrt(),
        _ => 0.0,
    };
    let (sh, ch) = if kind == 0 {
        (1.0, 1.0)
    } else {
        let mu = (1.0 / eps).asinh() / n as f64;
        (mu.sinh(), mu.cosh())
    };
    let mut v = vec![];
    for i in 0..n / 2 {
        let th = PI * (2 * i + 1) as f64 / (2 * n) as f64;
        let (re, im) = (-sh * th.sin(), ch * th.cos());
        let m = re * re + im * im;
        v.push(if kind == 2 {
            // 극점은 1형의 역수, 영점은 ±i/cosθ
            make([th.cos().powi(2), 0.0, 1.0], [m, -2.0 * re, 1.0])
        } else {
            make([0.0, 0.0, 1.0], [1.0 / m, -2.0 * re / m, 1.0])
        });
    }
    if n % 2 == 1 {
        let d = if kind == 2 { sh } else { 1.0 / sh };
        v.push(first(k, d, high));
    } else if kind == 1 {
        // 짝수 차수의 1형은 통과 대역의 바닥이 0 dB보다 낮아야 함
        let g = 1.0 / (1.0 + eps * eps).sqrt();
        let b = &mut v[0];
        b.b0 *= g;
        b.b1 *= g;
        b.b2 *= g;
    }
    v
}
/// 1차 구간: 1 / (d·s + 1)
fn first(k: f64, d: f64, high: bool) -> Biquad {
    if high {
        // s → 1/s: s / (s + d)
        let a = 1.0 / k;
        Biquad::raw(a, -a, 0.0, a + d, d - a, 0.0)
    } else {
        let a = d / k;
        Biquad::raw(1.0, 1.0, 0.0, a + 1.0, 1.0 - a, 0.0)
    }
}
fn notch(sr: f64, f: f64, q: f64) -> Biquad {
    let (c, s) = Biquad::w(sr, f);
    let al = s / (2.0 * q);
    Biquad::raw(1.0, -2.0 * c, 1.0, 1.0 + al, -2.0 * c, 1.0 - al)
}
fn bandpass(sr: f64, f: f64, q: f64) -> Biquad {
    let (c, s) = Biquad::w(sr, f);
    let al = s / (2.0 * q);
    Biquad::raw(al, 0.0, -al, 1.0 + al, -2.0 * c, 1.0 - al)
}

/// 바이쿼드를 줄줄이 이은 필터들 (위아래 자르기, 정밀 필터, 노치, 그래픽 EQ, 셸프)
#[derive(Clone, Copy, PartialEq)]
pub enum BankKind {
    Filter,
    Classic,
    Notch,
    Geq,
    Shelf,
}
#[derive(Clone)]
pub struct Bank {
    k: BankKind,
    sr: f64,
    b: Vec<Biquad>,
    g: f32,
}
impl Bank {
    pub fn new(k: BankKind, sr: f64) -> Self {
        Bank { k, sr, b: vec![], g: 1.0 }
    }
}
impl Fx for Bank {
    fn process(&mut self, b: &mut [Fr]) {
        for q in self.b.iter_mut() {
            q.run(b);
        }
        if self.g != 1.0 {
            for f in b.iter_mut() {
                f[0] *= self.g;
                f[1] *= self.g;
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let sr = self.sr;
        let mut v = vec![];
        match self.k {
            BankKind::Filter => {
                let n = [1, 2, 4, 6, 8][(s.g("slope", 2.0) as usize).min(4)];
                let (lo, hi) = (s.g("lo", 20.0), s.g("hi", 20000.0));
                if lo > 20.5 {
                    v.extend(sections(0, true, n, sr, lo, 0.0, 0.0));
                }
                if hi < 19990.0 {
                    v.extend(sections(0, false, n, sr, hi, 0.0, 0.0));
                }
            }
            BankKind::Classic => {
                let n = (s.g("order", 6.0).round() as usize).clamp(1, 10);
                let ty = s.g("type", 0.0) as u8;
                v = sections(ty, s.g("pass", 0.0) > 0.5, n, sr, s.g("freq", 1000.0), s.g("ripple", 1.0).max(0.01), s.g("att", 40.0).max(1.0));
            }
            BankKind::Notch => {
                let f = s.g("freq", 60.0);
                for i in 1..=(s.g("n", 1.0).round() as usize).clamp(1, 30) {
                    let h = f * i as f64;
                    if h < sr * 0.47 {
                        v.push(notch(sr, h, s.g("q", 20.0).max(0.1) * i as f64)); // 배음에서도 지우는 폭(Hz)을 같게
                    }
                }
            }
            BankKind::Geq => {
                for i in 0..10 {
                    let (f, g) = (31.25 * 2f64.powi(i), s.g(&format!("g{}", i + 1), 0.0));
                    if g.abs() > 0.01 && f < sr * 0.47 {
                        v.push(Biquad::peak(sr, f, 1.41, g));
                    }
                }
            }
            BankKind::Shelf => {
                let (lo, hi) = (s.g("lo", 0.0), s.g("hi", 0.0));
                if lo.abs() > 0.01 {
                    v.push(Biquad::lowshelf(sr, s.g("lof", 250.0), lo));
                }
                if hi.abs() > 0.01 {
                    v.push(Biquad::highshelf(sr, s.g("hif", 4000.0), hi));
                }
                self.g = db(s.g("gain", 0.0)) as f32;
            }
        }
        // 구성이 같으면 계수만 바꿔 소리가 튀지 않게
        if v.len() == self.b.len() {
            for (a, b) in self.b.iter_mut().zip(v) {
                a.coef(b);
            }
        } else {
            self.b = v;
        }
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 자유 곡선 EQ / 주파수 지우기: 선형 위상 FIR을 FFT로 ----------
const FN: usize = 8192;
const FB: usize = FN / 2; // 한 번에 처리하는 샘플, 필터 길이 = FB + 1
#[derive(Clone)]
pub struct Fir {
    sr: f64,
    curve: bool,
    h: (Vec<f64>, Vec<f64>),
    inb: Vec<Fr>,
    out: Vec<Fr>,
    pos: usize,
}
impl Fir {
    pub fn new(sr: f64, curve: bool) -> Self {
        Fir { sr, curve, h: (vec![], vec![]), inb: vec![[0.0; 2]; FN], out: vec![[0.0; 2]; FB], pos: 0 }
    }
    /// 그 주파수에서의 음량(dB)
    fn gain(&self, s: &FxSpec, pts: &[(f64, f64)], f: f64) -> f64 {
        if !self.curve {
            let (a, b) = (s.g("lo", 2000.0), s.g("hi", 4000.0));
            let (a, b) = (a.min(b), a.max(b));
            return if f >= a && f <= b { s.g("gain", -80.0) } else { 0.0 };
        }
        curve_at(pts, f.max(1.0).ln())
    }
}
/// 점들을 매끄럽게 잇는 곡선 (튀어나오지 않는 3차 보간). 점의 x는 ln(Hz), 양 끝 밖은 평평
pub fn curve_at(p: &[(f64, f64)], x: f64) -> f64 {
    let n = p.len();
    if n == 0 {
        return 0.0;
    }
    if x <= p[0].0 {
        return p[0].1;
    }
    if x >= p[n - 1].0 {
        return p[n - 1].1;
    }
    let i = p.partition_point(|q| q.0 <= x) - 1;
    let slope = |j: usize| (p[j + 1].1 - p[j].1) / (p[j + 1].0 - p[j].0);
    let tan = |j: usize| {
        if j == 0 || j == n - 1 {
            return 0.0;
        }
        let (a, b) = (slope(j - 1), slope(j));
        if a * b <= 0.0 {
            0.0
        } else {
            2.0 * a * b / (a + b)
        }
    };
    let h = p[i + 1].0 - p[i].0;
    let t = (x - p[i].0) / h;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * p[i].1 + (t3 - 2.0 * t2 + t) * h * tan(i) + (3.0 * t2 - 2.0 * t3) * p[i + 1].1 + (t3 - t2) * h * tan(i + 1)
}
impl Fx for Fir {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            let x = *f;
            *f = self.out[self.pos];
            self.inb[FN - FB + self.pos] = x;
            self.pos += 1;
            if self.pos == FB {
                self.pos = 0;
                let mut re: Vec<f64> = self.inb.iter().map(|f| f[0] as f64).collect();
                let mut im: Vec<f64> = self.inb.iter().map(|f| f[1] as f64).collect();
                fft(&mut re, &mut im, false);
                for k in 0..FN {
                    let (a, b) = (re[k], im[k]);
                    re[k] = a * self.h.0[k] - b * self.h.1[k];
                    im[k] = a * self.h.1[k] + b * self.h.0[k];
                }
                fft(&mut re, &mut im, true);
                for i in 0..FB {
                    self.out[i] = [re[FN - FB + i] as f32, im[FN - FB + i] as f32];
                }
                self.inb.copy_within(FB.., 0);
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let mut pts: Vec<(f64, f64)> =
            (1..=s.g("n", 0.0) as usize).map(|i| (s.g(&format!("f{i}"), 1000.0).max(1.0).ln(), s.g(&format!("g{i}"), 0.0))).collect();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        pts.dedup_by(|a, b| a.0 - b.0 < 1e-6);
        let mut re = vec![0f64; FN];
        let mut im = vec![0f64; FN];
        for k in 0..=FN / 2 {
            re[k] = db(self.gain(s, &pts, k as f64 * self.sr / FN as f64));
            re[(FN - k) % FN] = re[k];
        }
        fft(&mut re, &mut im, true);
        let half = FB / 2;
        let mut h = vec![0f64; FN];
        for i in 0..=FB {
            let d = i as i64 - half as i64;
            let w = 0.42 + 0.5 * (PI * d as f64 / (half as f64 + 1.0)).cos() + 0.08 * (2.0 * PI * d as f64 / (half as f64 + 1.0)).cos();
            h[i] = re[d.rem_euclid(FN as i64) as usize] * w;
        }
        let mut hi = vec![0f64; FN];
        fft(&mut h, &mut hi, false);
        self.h = (h, hi);
    }
    fn latency(&self) -> usize {
        FB + FB / 2
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 와우 ----------
#[derive(Clone)]
pub struct Wah {
    sr: f64,
    q: Biquad,
    ph: f64,
    dph: f64,
    res: f64,
    base: f64,
    dep: f64,
    n: u32,
    dry: f32,
    wet: f32,
}
impl Wah {
    pub fn new(sr: f64) -> Self {
        Wah { sr, q: Biquad::lowpass(sr, 1000.0, 1.0), ph: 0.0, dph: 0.0, res: 1.0, base: 0.3, dep: 0.7, n: 0, dry: 0.0, wet: 1.0 }
    }
}
impl Fx for Wah {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            if self.n % 16 == 0 {
                let x = self.base + (1.0 - self.base) * self.dep * (0.5 - 0.5 * self.ph.cos());
                self.q.coef(Biquad::lowpass(self.sr, 150.0 * 40f64.powf(x), self.res));
            }
            self.n = self.n.wrapping_add(1);
            self.ph = (self.ph + self.dph) % (2.0 * PI);
            for ch in 0..2 {
                let y = self.q.tick(ch, f[ch] as f64) as f32;
                f[ch] = f[ch] * self.dry + y * self.wet;
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.dph = 2.0 * PI * s.g("rate", 1.5) / self.sr;
        self.dep = s.g("depth", 70.0) / 100.0;
        self.base = s.g("base", 30.0) / 100.0;
        self.res = s.g("res", 2.5).max(0.3);
        let (d, w) = mix_gains(s.g("mix", 100.0));
        // 공진으로 커지는 만큼 조금 줄임
        (self.dry, self.wet) = (d, w / self.res.max(1.0).powf(0.35) as f32);
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 보코더: 말소리의 주파수별 세기를 다른 소리에 입힘 ----------
#[derive(Clone)]
pub struct Vocoder {
    sr: f64,
    bands: Vec<([Biquad; 2], f64)>, // 채널 0 = 말소리, 1 = 악기
    n: usize,
    car: u8, // 0 톱니파, 1 잡음, 2 오른쪽 채널
    ph: f64,
    dph: f64,
    seed: u32,
    e: f64,
    lev: (f64, f64),
    slow: f64,
    dry: f32,
    wet: f32,
}
impl Vocoder {
    pub fn new(sr: f64) -> Self {
        Vocoder { sr, bands: vec![], n: 0, car: 0, ph: 0.0, dph: 0.0, seed: 1, e: 0.0, lev: (0.0, 0.0), slow: 0.0, dry: 0.0, wet: 1.0 }
    }
    fn noise(&mut self) -> f64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed as f64 / u32::MAX as f64 * 2.0 - 1.0
    }
}
impl Fx for Vocoder {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            let (m, c) = if self.car == 2 {
                (f[0] as f64, f[1] as f64)
            } else {
                let r = self.noise();
                self.ph += self.dph;
                if self.ph >= 1.0 {
                    self.ph -= 1.0;
                }
                // 모서리를 다듬은 톱니파 + 자음이 들리게 잡음 조금
                let (t, dt) = (self.ph, self.dph);
                let fix = if t < dt {
                    let x = t / dt;
                    x + x - x * x - 1.0
                } else if t > 1.0 - dt {
                    let x = (t - 1.0) / dt;
                    x * x + x + x + 1.0
                } else {
                    0.0
                };
                let saw = 2.0 * t - 1.0 - fix;
                ((f[0] + f[1]) as f64 * 0.5, if self.car == 1 { r } else { saw + r * 0.12 })
            };
            let mut y = 0.0;
            for (q, e) in self.bands.iter_mut() {
                let [q0, q1] = q;
                let a = q1.tick(0, q0.tick(0, m)).abs();
                let k = q1.tick(1, q0.tick(1, c));
                *e = a + (*e - a) * self.e;
                y += k * *e;
            }
            // 원래 말소리와 비슷한 크기로
            self.lev.0 = m * m + (self.lev.0 - m * m) * self.slow;
            self.lev.1 = y * y + (self.lev.1 - y * y) * self.slow;
            let g = ((self.lev.0 + 1e-12) / (self.lev.1 + 1e-12)).sqrt().min(200.0);
            let y = (y * g) as f32 * self.wet;
            f[0] = f[0] * self.dry + y;
            f[1] = f[1] * self.dry + y;
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let n = (s.g("bands", 24.0).round() as usize).clamp(4, 60);
        if n != self.n {
            self.n = n;
            let (lo, hi) = (80f64, (self.sr * 0.45).min(12000.0));
            let r = (hi / lo).powf(1.0 / n as f64);
            self.bands = (0..n)
                .map(|i| {
                    let q = bandpass(self.sr, lo * r.powf(i as f64 + 0.5), 1.0 / (r.sqrt() - 1.0 / r.sqrt()));
                    ([q, q], 0.0)
                })
                .collect();
        }
        self.car = s.g("car", 0.0) as u8;
        self.dph = s.g("freq", 110.0) / self.sr;
        self.e = coef(12.0, self.sr);
        self.slow = coef(60.0, self.sr);
        (self.dry, self.wet) = mix_gains(s.g("mix", 100.0));
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 보컬 없애기 / 뽑기: 양쪽에 똑같이 들어 있는(가운데) 소리 찾기 ----------
const VN: usize = 4096;
#[derive(Clone)]
pub struct Vocal {
    sr: f64,
    win: Vec<f64>,
    inb: Vec<Fr>,
    ola: Vec<Fr>,
    pos: usize,
    keep: bool, // true = 가운데만 남김
    pow: f64,
    lo: f64,
    hi: f64,
}
impl Vocal {
    const HOP: usize = VN / 4;
    pub fn new(sr: f64) -> Self {
        Vocal {
            sr,
            win: (0..VN).map(|i| (PI * (i as f64 + 0.5) / VN as f64).sin()).collect(),
            inb: vec![[0.0; 2]; VN],
            ola: vec![[0.0; 2]; VN],
            pos: 0,
            keep: false,
            pow: 1.0,
            lo: 0.0,
            hi: 0.0,
        }
    }
    fn frame(&mut self) {
        let mut re: Vec<f64> = (0..VN).map(|i| self.inb[i][0] as f64 * self.win[i]).collect();
        let mut im: Vec<f64> = (0..VN).map(|i| self.inb[i][1] as f64 * self.win[i]).collect();
        fft(&mut re, &mut im, false);
        for k in 0..=VN / 2 {
            let m = (VN - k) % VN;
            // 묶어서 변환한 것을 왼쪽·오른쪽으로 나눔
            let l = ((re[k] + re[m]) * 0.5, (im[k] - im[m]) * 0.5);
            let r = ((im[k] + im[m]) * 0.5, (re[m] - re[k]) * 0.5);
            let f = k as f64 * self.sr / VN as f64;
            let same = (2.0 * (l.0 * r.0 + l.1 * r.1) / (l.0 * l.0 + l.1 * l.1 + r.0 * r.0 + r.1 * r.1 + 1e-20)).clamp(0.0, 1.0);
            let g = if f >= self.lo && f <= self.hi { same.powf(self.pow) } else { 0.0 };
            let c = ((l.0 + r.0) * 0.5 * g, (l.1 + r.1) * 0.5 * g);
            let (l, r) = if self.keep { (c, c) } else { ((l.0 - c.0, l.1 - c.1), (r.0 - c.0, r.1 - c.1)) };
            re[k] = l.0 - r.1;
            im[k] = l.1 + r.0;
            re[m] = l.0 + r.1;
            im[m] = r.0 - l.1;
        }
        fft(&mut re, &mut im, true);
        for i in 0..VN {
            self.ola[i][0] += (re[i] * self.win[i] * 0.5) as f32;
            self.ola[i][1] += (im[i] * self.win[i] * 0.5) as f32;
        }
    }
}
impl Fx for Vocal {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            let x = *f;
            *f = self.ola[self.pos];
            self.inb[VN - Self::HOP + self.pos] = x;
            self.pos += 1;
            if self.pos == Self::HOP {
                self.pos = 0;
                self.ola.copy_within(Self::HOP.., 0);
                self.ola[VN - Self::HOP..].fill([0.0; 2]);
                self.frame();
                self.inb.copy_within(Self::HOP.., 0);
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        self.keep = s.g("act", 0.0) > 0.5;
        let k = (s.g("str", 50.0) - 50.0) / 20.0;
        self.pow = 2f64.powf(if self.keep { k } else { -k });
        (self.lo, self.hi) = (s.g("lo", 120.0), s.g("hi", 9000.0));
    }
    fn latency(&self) -> usize {
        VN
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 딜레이: 정해진 횟수만 반복 (공 튀기기, 반복마다 음높이 바꾸기) ----------
pub const DELAY_MAX: f64 = 12.0; // 초
/// 메아리마다의 시각(초)
pub fn delay_times(s: &FxSpec) -> Vec<f64> {
    let n = (s.g("n", 5.0).round() as usize).clamp(1, 20);
    let t = s.g("time", 300.0) / 1000.0;
    let mut at = 0.0;
    (1..=n)
        .map(|k| {
            at += match s.g("mode", 0.0) as u8 {
                0 => t,
                1 => t * (n - k + 1) as f64 / n as f64, // 점점 빠르게
                _ => t * k as f64 / n as f64,           // 점점 느리게
            };
            at
        })
        .filter(|v| *v <= DELAY_MAX)
        .collect()
}
#[derive(Clone)]
struct Tap {
    d: f64,
    g: f32,
    r: f64, // 음높이 배율
    ph: f64,
}
#[derive(Clone)]
pub struct Echoes {
    sr: f64,
    d: [Delay; 2],
    taps: Vec<Tap>,
    w: f64,
    dry: f32,
    wet: f32,
}
impl Echoes {
    pub fn new(sr: f64) -> Self {
        let n = ((DELAY_MAX + 0.1) * sr) as usize;
        Echoes { sr, d: [Delay::new(n), Delay::new(n)], taps: vec![], w: 0.05 * sr, dry: 1.0, wet: 1.0 }
    }
}
impl Fx for Echoes {
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            self.d[0].push(f[0]);
            self.d[1].push(f[1]);
            let mut o = [0f32; 2];
            for t in self.taps.iter_mut() {
                if t.r == 1.0 {
                    for c in 0..2 {
                        o[c] += self.d[c].at(t.d as usize + 1) * t.g;
                    }
                    continue;
                }
                // 읽는 위치를 조금씩 당기거나 밀어 음높이를 바꾸고, 두 머리를 번갈아 겹쳐 이음매를 숨김
                t.ph = (t.ph + (1.0 - t.r) / self.w).rem_euclid(1.0);
                for h in 0..2 {
                    let p = (t.ph + h as f64 * 0.5).fract();
                    let g = (PI * p).sin().powi(2) as f32 * t.g;
                    for c in 0..2 {
                        o[c] += self.d[c].lerp(t.d + 1.0 + p * self.w) * g;
                    }
                }
            }
            for c in 0..2 {
                f[c] = f[c] * self.dry + o[c] * self.wet;
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        let (lvl, semi) = (s.g("lvl", -6.0), s.g("semi", 0.0));
        let old = std::mem::take(&mut self.taps);
        self.taps = delay_times(s)
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                let k = (i + 1) as f64;
                let r = 2f64.powf(semi * k / 12.0).clamp(0.125, 8.0);
                Tap { d: t * self.sr, g: db(lvl * k) as f32, r: if semi.abs() < 0.01 { 1.0 } else { r }, ph: old.get(i).map_or(0.0, |o| o.ph) }
            })
            .collect();
        (self.dry, self.wet) = mix_gains(s.g("mix", 50.0));
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}

// ---------- 손상된 소리 복구 ----------
/// 선형 예측 계수(a[0] = 1)와 예측 오차의 크기
fn lpc(x: &[f64], order: usize) -> Vec<f64> {
    let n = x.len();
    let w: Vec<f64> = (0..n).map(|i| x[i] * (PI * (i as f64 + 0.5) / n as f64).sin()).collect();
    let mut r: Vec<f64> = (0..=order).map(|k| (k..n).map(|i| w[i] * w[i - k]).sum()).collect();
    r[0] = r[0] * (1.0 + 1e-9) + 1e-12;
    let mut a = vec![0.0; order + 1];
    a[0] = 1.0;
    let mut e = r[0];
    for i in 1..=order {
        let k = -(0..i).map(|j| a[j] * r[i - j]).sum::<f64>() / e;
        let p = a.clone();
        for j in 1..=i {
            a[j] = p[j] + k * p[i - j];
        }
        e *= 1.0 - k * k;
        if e <= 0.0 {
            break;
        }
    }
    a
}
/// x[a..b]를 앞뒤 소리에 자연스럽게 이어지도록 다시 만듦 (예측 오차가 가장 작은 값)
pub fn interpolate(x: &mut [f64], a: usize, b: usize) {
    let m = b - a;
    if m == 0 || a < 2 || b + 2 > x.len() {
        return;
    }
    let (p, q) = (x[a - 1], x[b]);
    for i in 0..m {
        x[a + i] = p + (q - p) * (i + 1) as f64 / (m + 1) as f64;
    }
    let order = 32.min(a.min(x.len() - b) / 2);
    if order < 2 {
        return;
    }
    for _ in 0..3 {
        let c = lpc(x, order);
        let r: Vec<f64> = (0..=order).map(|k| (0..=order - k).map(|j| c[j] * c[j + k]).sum()).collect();
        let at = |i: usize, j: usize| r.get(i.abs_diff(j)).copied().unwrap_or(0.0);
        // 대칭 연립방정식을 촐레스키로 풂 (띠 폭 = order)
        let mut l = vec![vec![0f64; order + 1]; m];
        let mut y = vec![0f64; m];
        for i in 0..m {
            let mut s = 0.0;
            for d in 1..=order {
                if a + i >= d && (a + i - d < a) {
                    s -= r[d] * x[a + i - d];
                }
                if a + i + d >= b && a + i + d < x.len() {
                    s -= r[d] * x[a + i + d];
                }
            }
            let lo = i.saturating_sub(order);
            for j in lo..=i {
                let mut v = at(i, j) + if i == j { r[0] * 1e-9 + 1e-15 } else { 0.0 };
                for k in lo.max(j.saturating_sub(order))..j {
                    v -= l[i][i - k] * l[j][j - k];
                }
                l[i][i - j] = if i == j { v.max(1e-18).sqrt() } else { v / l[j][0] };
            }
            for k in lo..i {
                s -= l[i][i - k] * y[k];
            }
            y[i] = s / l[i][0];
        }
        for i in (0..m).rev() {
            let mut s = y[i];
            for k in i + 1..(i + order + 1).min(m) {
                s -= l[k][k - i] * y[k];
            }
            y[i] = s / l[i][0];
        }
        if y.iter().any(|v| !v.is_finite()) {
            return;
        }
        x[a..b].copy_from_slice(&y);
    }
}

const RH: usize = 2048; // 한 번에 살피는 길이
const RC: usize = RH / 2; // 앞뒤로 더 보는 길이
#[derive(Clone)]
pub struct Mend {
    clip: bool, // true = 클리핑 복구, false = 클릭 제거
    pk: Vec<f32>,
    sr: f64,
    thr: f64,
    max: usize,
    g: f32,
    buf: Vec<Fr>,
    out: Vec<Fr>,
    pos: usize,
}
impl Mend {
    pub fn new(sr: f64, clip: bool, pk: Vec<f32>) -> Self {
        Mend { clip, pk, sr, thr: 0.0, max: 0, g: 1.0, buf: vec![[0.0; 2]; RH * 2], out: vec![[0.0; 2]; RH], pos: 0 }
    }
    fn mend(&mut self, ch: usize) {
        let mut x: Vec<f64> = self.buf.iter().map(|f| f[ch] as f64).collect();
        if x.iter().all(|v| v.abs() < 1e-7) {
            return;
        }
        let runs = if self.clip { self.clipped(&x, ch) } else { self.clicks(&x) };
        for (a, b) in &runs {
            // 둘레만 떼어서 계산 (빠르고 정확함)
            let (s, e) = (a.saturating_sub(512), (b + 512).min(x.len()));
            let was = x[*a..*b].to_vec();
            let mut p = x[s..e].to_vec();
            interpolate(&mut p, a - s, b - s);
            if self.clip {
                // 깎인 곳은 깎인 높이보다 커야 함. 지나치게 튀어 오르지는 않게
                let top = 2.0 * self.pk[ch] as f64;
                for (i, w) in was.iter().enumerate() {
                    let v = p[a - s + i];
                    p[a - s + i] = if *w > 0.0 { v.clamp(*w, top) } else { v.clamp(-top, *w) };
                }
            }
            x[*a..*b].copy_from_slice(&p[a - s..b - s]);
        }
        if !runs.is_empty() {
            for (f, v) in self.buf.iter_mut().zip(&x) {
                f[ch] = *v as f32;
            }
        }
    }
    /// 최대 크기 가까이에서 평평하게 이어지는 곳
    fn clipped(&self, x: &[f64], ch: usize) -> Vec<(usize, usize)> {
        let lim = self.pk[ch] as f64 * self.thr;
        let mut v = vec![];
        let mut i = RC;
        while lim > 1e-4 && i < RC + RH {
            let s = x[i].signum();
            if x[i] * s < lim {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < x.len() && x[j] * s >= lim {
                j += 1;
            }
            if j - i >= 3 && j - i <= 400 && j + 2 < x.len() {
                v.push((i, j));
            }
            i = j;
        }
        v
    }
    /// 앞 소리로 예측한 값에서 갑자기 크게 벗어나는 짧은 곳
    fn clicks(&self, x: &[f64]) -> Vec<(usize, usize)> {
        const P: usize = 24;
        let c = lpc(x, P);
        let e: Vec<f64> = (0..x.len()).map(|i| if i < P { 0.0 } else { (0..=P).map(|k| c[k] * x[i - k]).sum::<f64>().abs() }).collect();
        let mut m = e[P..].to_vec();
        let mid = m.len() / 2;
        m.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        // 거의 완벽히 예측되는 소리(순음 등)에서 아주 작은 오차를 클릭으로 보지 않게 바닥을 둠
        let loud = x.iter().fold(0f64, |a, v| a.max(v.abs()));
        let lim = (m[mid] / 0.6745).max(loud * 0.002) * self.thr;
        let mut v: Vec<(usize, usize)> = vec![];
        for i in RC..RC + RH {
            if e[i] < lim {
                continue;
            }
            match v.last_mut() {
                Some(l) if i - l.1 <= P => l.1 = i + 1,
                _ => v.push((i, i + 1)),
            }
        }
        // 예측 오차는 클릭이 끝난 뒤에도 잠시 남음. 너무 긴 것은 타악기 같은 진짜 소리
        v.into_iter().filter(|(a, b)| b - a <= self.max + P).map(|(a, b)| (a - 1, (b + 1).min(x.len() - 4))).collect()
    }
}
impl Fx for Mend {
    // 들어온 소리가 두 번 밀려난 뒤 나감: 지연 = 2 * RH
    fn process(&mut self, b: &mut [Fr]) {
        for f in b.iter_mut() {
            let x = *f;
            let o = self.out[self.pos];
            *f = [o[0] * self.g, o[1] * self.g];
            self.buf[RH + self.pos] = x;
            self.pos += 1;
            if self.pos == RH {
                self.pos = 0;
                self.mend(0);
                self.mend(1);
                self.out.copy_from_slice(&self.buf[..RH]);
                self.buf.copy_within(RH.., 0);
            }
        }
    }
    fn set(&mut self, s: &FxSpec) {
        if self.clip {
            self.thr = s.g("lim", 95.0) / 100.0;
            self.g = db(s.g("gain", -6.0)) as f32;
        } else {
            self.thr = 60.0 * (5.0 / 60.0f64).powf(s.g("sens", 50.0) / 100.0); // 민감할수록 낮은 기준
            self.max = (s.g("len", 1.0) / 1000.0 * self.sr) as usize;
        }
    }
    fn latency(&self) -> usize {
        RH * 2
    }
    fn boxed(&self) -> Box<dyn Fx> {
        Box::new(self.clone())
    }
}
