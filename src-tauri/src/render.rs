// 렌더링: 편집 목록(구간) → 속도/음높이 → 효과 → 음량/페이드 → 리미터
// 디스크의 PCM에서 필요한 만큼만 읽으므로 긴 파일도 메모리를 거의 쓰지 않습니다.
use crate::dsp::{self, db, extra, Biquad, Fr, Fx, FxSpec, Limiter, Loudness};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::os::windows::fs::FileExt;
use std::sync::{LazyLock, Mutex};

/// 남길 구간 하나 (원본 기준 초). g: 음량 배율 (0 = 무음 처리)
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
pub struct Range {
    pub a: f64,
    pub b: f64,
    pub g: f64,
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ClipSpec {
    pub pcm: String, // f32le 인터리브 파일
    pub rate: u32,
    pub ch: u32,
    pub frames: i64,
    pub ranges: Vec<Range>,
    pub reverse: bool,
    pub speed: f64,
    pub keep_pitch: bool,
    pub pitch: f64, // 반음
    pub loop_ms: f64, // 0보다 크면 매끄러운 루프 (끝과 시작을 이만큼 겹침)
    pub fx: Vec<FxSpec>,
    pub norm: String, // off | peak | lufs
    pub norm_target: f64,
    pub gain: f64, // dB
    pub fade_in: f64,
    pub fade_out: f64,
    pub curve: String, // 페이드 모양: sine | linear | exp | log | s | studio
    pub low: f64,      // 페이드의 가장 작은 음량 (배율)
    pub tail: bool,
    pub smear: bool,          // 느리게 할 때 알아볼 수 없게 번지게 (아주 길게 늘이기)
    pub fix: Vec<(f64, f64)>, // 앞뒤에 맞춰 다시 만들 짧은 구간들 (원본 기준 초)
}
impl Default for ClipSpec {
    fn default() -> Self {
        ClipSpec {
            pcm: String::new(),
            rate: 48000,
            ch: 2,
            frames: 0,
            ranges: vec![],
            reverse: false,
            speed: 1.0,
            keep_pitch: true,
            pitch: 0.0,
            loop_ms: 0.0,
            fx: vec![],
            norm: "off".into(),
            norm_target: -1.0,
            gain: 0.0,
            fade_in: 0.0,
            fade_out: 0.0,
            curve: "sine".into(),
            low: 0.0,
            tail: true,
            smear: false,
            fix: vec![],
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MixItem {
    pub clip: ClipSpec,
    pub start: f64,
    #[serde(default)]
    pub x_in: f64,
    #[serde(default)]
    pub x_out: f64,
    /// 다른 트랙의 소리에 맞춰 줄이는 양: (이 항목 안의 초, dB) 점들을 직선으로 이음
    #[serde(default)]
    pub duck: Vec<(f64, f64)>,
}

/// 여러 클립을 시간 위에 놓은 것 (편집 화면의 타임라인)
#[derive(Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MixSpec {
    pub rate: u32,
    pub items: Vec<MixItem>,
    pub norm: String, // off | peak | lufs
    pub target: f64,
    pub from: f64, // 이 부분만 (초). to가 없으면 끝까지
    pub to: Option<f64>,
    pub loop_ms: f64, // 0보다 크면 끝과 처음을 이만큼 겹쳐 매끄럽게 반복
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Spec {
    Clip { clip: ClipSpec },
    Mix(MixSpec),
}

pub trait Render: Send {
    fn total(&self) -> i64;
    /// 다음에 나올 소리의 위치
    fn pos(&self) -> i64;
    /// out에 이어지는 소리를 채움. 끝나면 0
    fn pull(&mut self, out: &mut [Fr]) -> Result<usize, String>;
    /// 재생 중 설정 변경. 이어서 재생할 수 없는 변경이면 false
    fn update(&mut self, _s: &Spec, _gain: f64) -> bool {
        false
    }
}

// ---------- PCM 읽기 ----------
const BLOCK: i64 = 16384;
const FIX_MAX: i64 = 6000;
struct Pcm {
    f: File,
    ch: usize,
    frames: i64,
    at: i64, // 캐시한 블록 번호
    n: usize,
    buf: Vec<f32>,
    fix: Vec<(i64, Vec<f32>)>, // 다시 만든 짧은 구간: (시작 샘플, 소리)
}
impl Pcm {
    fn open(path: &str, ch: usize, frames: i64) -> Result<Self, String> {
        let f = File::open(path).map_err(|e| format!("{path}: {e}"))?;
        Ok(Pcm { f, ch, frames, at: -1, n: 0, buf: vec![0.0; BLOCK as usize * ch], fix: vec![] })
    }
    /// 튀거나 끊긴 곳 [a, b)를 앞뒤 소리에 이어지게 다시 만들어 둠
    fn mend(&mut self, path: &str, a: i64, b: i64) -> Result<(), String> {
        let (a, b) = (a.clamp(0, self.frames), b.clamp(0, self.frames).min(a + FIX_MAX));
        let (s, e) = ((a - 1024).max(0), (b + 1024).min(self.frames));
        if b <= a {
            return Ok(());
        }
        let raw = read_raw(path, self.ch, s as u64, (e - s) as usize)?;
        let v: Vec<f32> = raw.chunks_exact(4).map(|x| f32::from_le_bytes(x.try_into().unwrap())).collect();
        let (ch, i, j) = (self.ch, (a - s) as usize, (b - s) as usize);
        let mut out = vec![0f32; (j - i) * ch];
        for c in 0..ch {
            let mut x: Vec<f64> = v.iter().skip(c).step_by(ch).map(|v| *v as f64).collect();
            if x.len() < j {
                return Ok(());
            }
            extra::interpolate(&mut x, i, j);
            for k in i..j {
                out[(k - i) * ch + c] = x[k] as f32;
            }
        }
        self.fix.push((a, out));
        Ok(())
    }
    fn load(&mut self, blk: i64) -> Result<(), String> {
        if self.at == blk {
            return Ok(());
        }
        let bytes = unsafe { std::slice::from_raw_parts_mut(self.buf.as_mut_ptr() as *mut u8, self.buf.len() * 4) };
        let mut off = (blk * BLOCK) as u64 * self.ch as u64 * 4;
        let mut got = 0;
        while got < bytes.len() {
            let n = self.f.seek_read(&mut bytes[got..], off).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            got += n;
            off += n as u64;
        }
        self.n = got / (4 * self.ch);
        for (a, v) in &self.fix {
            for (i, x) in v.iter().enumerate() {
                let p = *a * self.ch as i64 + i as i64 - blk * BLOCK * self.ch as i64;
                if p >= 0 && (p as usize) < self.n * self.ch {
                    self.buf[p as usize] = *x;
                }
            }
        }
        self.at = blk;
        Ok(())
    }
    /// out[i] = w(i) * 소리[pos+i] 를 더함. 범위를 벗어난 곳은 0
    fn add(&mut self, pos: i64, out: &mut [Fr], w: impl Fn(usize) -> f32) -> Result<(), String> {
        let mut i = 0usize;
        while i < out.len() {
            let p = pos + i as i64;
            if p < 0 {
                i += ((-p) as usize).min(out.len() - i);
                continue;
            }
            if p >= self.frames {
                break;
            }
            let blk = p / BLOCK;
            self.load(blk)?;
            let o = (p - blk * BLOCK) as usize;
            let n = (BLOCK as usize - o).min(out.len() - i);
            for k in 0..n.min(self.n.saturating_sub(o)) {
                let g = w(i + k);
                let (l, r) = if self.ch == 1 {
                    let v = self.buf[o + k];
                    (v, v)
                } else {
                    (self.buf[(o + k) * 2], self.buf[(o + k) * 2 + 1])
                };
                out[i + k][0] += l * g;
                out[i + k][1] += r * g;
            }
            i += n;
        }
        Ok(())
    }
}

/// f32 PCM 원본 읽기 (확대한 파형 그리기용)
pub fn read_raw(path: &str, ch: usize, start: u64, frames: usize) -> Result<Vec<u8>, String> {
    let f = File::open(path).map_err(|e| e.to_string())?;
    let mut out = vec![0u8; frames * ch * 4];
    let (mut got, base) = (0, start * ch as u64 * 4);
    while got < out.len() {
        let n = f.seek_read(&mut out[got..], base + got as u64).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        got += n;
    }
    out.truncate(got);
    Ok(out)
}

// ---------- 편집 결과 읽기 (구간 이어 붙이기, 거꾸로, 루프) ----------
struct Seg {
    src: i64,
    len: i64,
    out: i64,
    g: f32,
}
struct Source {
    pcm: Pcm,
    segs: Vec<Seg>,
    full: i64, // 이어 붙인 길이
    len: i64,  // 루프 겹침을 뺀 길이
    xf: i64,
    lx: i64,
    reverse: bool,
    looped: bool,
    edge: (i64, i64), // 잘린 양 끝의 '틱' 소리 방지용 아주 짧은 페이드
    tmp: Vec<Fr>,
}
impl Source {
    /// (구간들, 이어 붙인 길이, 루프로 겹치는 길이)
    fn layout(s: &ClipSpec) -> Result<(Vec<Seg>, i64, i64), String> {
        let r = s.rate as f64;
        let mut segs: Vec<Seg> = vec![];
        let mut out = 0;
        for x in &s.ranges {
            let a = ((x.a * r).round() as i64).clamp(0, s.frames);
            let b = ((x.b * r).round() as i64).clamp(0, s.frames);
            if b > a {
                segs.push(Seg { src: a, len: b - a, out, g: x.g as f32 });
                out += b - a;
            }
        }
        if segs.is_empty() {
            return Err("empty".into());
        }
        let lx = if s.loop_ms > 0.0 { ((s.loop_ms / 1000.0 * r) as i64).min(out / 2) } else { 0 };
        Ok((segs, out, lx))
    }
    fn new(s: &ClipSpec) -> Result<Self, String> {
        let r = s.rate as f64;
        let (segs, out, lx) = Self::layout(s)?;
        let looped = s.loop_ms > 0.0;
        let cut_a = segs[0].src > 0;
        let last = segs.last().unwrap();
        let cut_b = last.src + last.len < s.frames;
        let e = |on: bool, ms: f64| if on && !looped { ((ms / 1000.0 * r) as i64).min(out / 4) } else { 0 };
        let mut pcm = Pcm::open(&s.pcm, s.ch.clamp(1, 2) as usize, s.frames)?;
        for (a, b) in &s.fix {
            pcm.mend(&s.pcm, (a * r).round() as i64, (b * r).round() as i64)?;
        }
        Ok(Source {
            pcm,
            edge: (e(cut_a, 1.0), e(cut_b, 3.0)),
            segs,
            full: out,
            len: out - lx,
            xf: (0.003 * r) as i64,
            lx,
            reverse: s.reverse,
            looped,
            tmp: vec![],
        })
    }

    /// 이어 붙인 타임라인에서 읽어 더함 (w: 가중치)
    fn base(&mut self, pos: i64, out: &mut [Fr], w: &dyn Fn(usize) -> f32) -> Result<(), String> {
        let end = pos + out.len() as i64;
        let mut i = self.segs.partition_point(|s| s.out + s.len <= pos);
        while i < self.segs.len() && self.segs[i].out < end {
            let (so, sl, ss, g) = (self.segs[i].out, self.segs[i].len, self.segs[i].src, self.segs[i].g);
            // 다음 구간과 3ms 겹쳐 '틱' 소리 없이 이어 붙임
            let nx = self.segs.get(i + 1).map(|n| (n.src, n.g, n.len));
            let x = match nx {
                Some((_, _, nl)) => self.xf.min(sl / 2).min(nl / 2),
                None => 0,
            };
            let xs = so + sl - x;
            let (a, b) = (so.max(pos), (so + sl).min(end));
            let o = (a - pos) as usize;
            let edge = self.edge;
            let full = self.full;
            let shape = move |p: i64| -> f32 {
                let mut v = 1.0f32;
                if p < edge.0 {
                    v *= (p as f32 + 0.5) / edge.0 as f32;
                }
                if full - p <= edge.1 {
                    v *= (full - p) as f32 / (edge.1 as f32 + 1.0);
                }
                v
            };
            let fade = |k: usize| -> f32 {
                let p = a + k as i64;
                let v = if p >= xs { 1.0 - (p - xs) as f32 / x as f32 } else { 1.0 };
                v * g * shape(p) * w(o + k)
            };
            if g != 0.0 {
                self.pcm.add(ss + (a - so), &mut out[o..(b - pos) as usize], fade)?;
            }
            if let Some((ns, ng, _)) = nx {
                if x > 0 && b > xs && ng != 0.0 {
                    let a2 = a.max(xs);
                    let o2 = (a2 - pos) as usize;
                    self.pcm.add(ns - x + (a2 - xs), &mut out[o2..(b - pos) as usize], |k| {
                        (a2 + k as i64 - xs) as f32 / x as f32 * ng * w(o2 + k)
                    })?;
                }
            }
            i += 1;
        }
        Ok(())
    }

    /// 거꾸로까지 적용해서 [pos, pos+n) 읽기 (범위 밖은 0)
    fn dir(&mut self, pos: i64, out: &mut [Fr], w: &dyn Fn(usize) -> f32) -> Result<(), String> {
        if !self.reverse {
            return self.base(pos, out, w);
        }
        let n = out.len();
        let mut t = vec![[0f32; 2]; n];
        self.base(self.full - pos - n as i64, &mut t, &|_| 1.0)?;
        for i in 0..n {
            let g = w(i);
            out[i][0] += t[n - 1 - i][0] * g;
            out[i][1] += t[n - 1 - i][1] * g;
        }
        Ok(())
    }

    /// 덮어쓰기 읽기. 루프면 위치를 돌려 가며 끝없이 이어짐
    fn read(&mut self, pos: i64, out: &mut [Fr]) -> Result<(), String> {
        out.fill([0.0; 2]);
        if !self.looped {
            return self.dir(pos, out, &|_| 1.0);
        }
        let n = out.len();
        let mut i = 0;
        while i < n {
            let p = (pos + i as i64).rem_euclid(self.len);
            let lx = self.lx;
            // 겹침 구간(앞 lx)과 나머지로 나눠 처리
            let end = if p < lx { lx } else { self.len };
            let m = ((end - p) as usize).min(n - i);
            let mut t = std::mem::take(&mut self.tmp);
            t.clear();
            t.resize(m, [0.0; 2]);
            if p < lx {
                let ph = move |k: usize| (p + k as i64) as f32 / lx as f32 * std::f32::consts::FRAC_PI_2;
                self.dir(p, &mut t, &move |k| ph(k).sin())?;
                let tail = self.len + p;
                self.dir(tail, &mut t, &move |k| ph(k).cos())?;
            } else {
                self.dir(p, &mut t, &|_| 1.0)?;
            }
            out[i..i + m].copy_from_slice(&t);
            self.tmp = t;
            i += m;
        }
        Ok(())
    }
}

// ---------- 속도 / 음높이 ----------
// WSOLA로 길이를 바꾸고(음높이 유지), 싱크 보간 리샘플링으로 음높이를 바꿈
struct Stretch {
    tempo: f64,
    q: f64,
    hop: i64,
    seek: i64,
    k: i64,
    prev: i64,
    buf: Vec<Fr>, // 늘인 소리 (리샘플러 입력)
    base: i64,
    win: Vec<f32>,
    pos: i64, // 다음 출력 위치
    table: Vec<f32>,
    smear: bool,
    half: Vec<Fr>, // 번지게 늘일 때: 앞 조각의 뒤 절반
}
const ZC: usize = 16;
const PH: usize = 512;
impl Stretch {
    fn new(sr: f64, tempo: f64, q: f64, start: i64, smear: bool) -> Self {
        let smear = smear && tempo < 0.999;
        let hop = if smear { ((sr * 0.125) as usize).next_power_of_two() as i64 } else { (sr * 0.028) as i64 };
        let mut table = vec![0f32; ZC * PH + 2];
        let i0 = |x: f64| {
            let (mut s, mut t, mut k) = (1.0, 1.0, 1.0);
            while t > 1e-10 * s {
                t *= (x / (2.0 * k)).powi(2);
                s += t;
                k += 1.0;
            }
            s
        };
        let ib = i0(8.0);
        for (i, v) in table.iter_mut().enumerate() {
            let x = i as f64 / PH as f64;
            let r = x / ZC as f64;
            let sinc = if x == 0.0 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
            *v = if r >= 1.0 { 0.0 } else { (sinc * i0(8.0 * (1.0 - r * r).sqrt()) / ib) as f32 };
        }
        let fc = (1.0 / q).min(1.0) * 0.97;
        let half = (ZC as f64 / fc).ceil() as i64 + 2;
        let from = (start as f64 * q).floor() as i64 - half; // 늘인 소리에서 처음 필요한 위치
        let stretching = (tempo - 1.0).abs() > 1e-6;
        let k = if stretching { from.div_euclid(hop) } else { 0 };
        let base = if stretching { k * hop } else { from };
        Stretch {
            tempo,
            q,
            hop,
            seek: (sr * 0.014) as i64,
            k,
            prev: (k as f64 * hop as f64 * tempo).round() as i64 - hop,
            buf: vec![],
            base,
            win: (0..hop).map(|i| 0.5 - 0.5 * (std::f32::consts::PI * (i as f32 + 0.5) / hop as f32).cos()).collect(),
            pos: start,
            table,
            smear,
            half: vec![],
        }
    }

    /// k번째 조각: 주파수별 세기는 그대로 두고 위상만 섞어서, 멈춘 듯 이어지는 소리로
    fn cloud(&mut self, src: &mut Source, k: i64) -> Result<Vec<Fr>, String> {
        let n = 2 * self.hop as usize;
        let mid = ((k as f64 + 1.0) * self.hop as f64 * self.tempo).round() as i64;
        let mut x = vec![[0f32; 2]; n];
        src.read(mid - self.hop, &mut x)?;
        let w = |i: usize| (std::f64::consts::PI * (i as f64 + 0.5) / n as f64).sin();
        let mut re: Vec<f64> = (0..n).map(|i| x[i][0] as f64 * w(i)).collect();
        let mut im: Vec<f64> = (0..n).map(|i| x[i][1] as f64 * w(i)).collect();
        dsp::fft(&mut re, &mut im, false);
        let mut seed = (k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        for i in 1..n / 2 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let a = (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 * std::f64::consts::PI;
            let (s, c) = a.sin_cos();
            // 왼쪽과 오른쪽을 똑같이 돌려 좌우 위치는 그대로
            for (j, s) in [(i, s), (n - i, -s)] {
                let (a, b) = (re[j], im[j]);
                re[j] = a * c - b * s;
                im[j] = a * s + b * c;
            }
        }
        dsp::fft(&mut re, &mut im, true);
        let g = std::f64::consts::SQRT_2;
        for i in 0..n {
            x[i] = [(re[i] * w(i) * g) as f32, (im[i] * w(i) * g) as f32];
        }
        Ok(x)
    }

    /// 늘인 소리를 end 위치까지 준비
    fn fill(&mut self, src: &mut Source, end: i64) -> Result<(), String> {
        while self.base + (self.buf.len() as i64) < end {
            if (self.tempo - 1.0).abs() <= 1e-6 {
                let at = self.base + self.buf.len() as i64;
                let o = self.buf.len();
                self.buf.resize(o + 4096, [0.0; 2]);
                src.read(at, &mut self.buf[o..])?;
                continue;
            }
            let h = self.hop as usize;
            if self.smear {
                if self.half.is_empty() {
                    self.half = self.cloud(src, self.k - 1)?.split_off(h);
                }
                let mut c = self.cloud(src, self.k)?;
                let half = c.split_off(h);
                self.buf.extend(c.iter().zip(&self.half).map(|(a, b)| [a[0] + b[0], a[1] + b[1]]));
                self.half = half;
                self.k += 1;
                continue;
            }
            let s = self.seek;
            let target = (self.k as f64 * self.hop as f64 * self.tempo).round() as i64;
            let cont = self.prev + self.hop;
            let mut r = vec![[0f32; 2]; h];
            src.read(cont, &mut r)?;
            let mut p = target;
            let mut seg = vec![[0f32; 2]; h + 2 * s as usize];
            src.read(target - s, &mut seg)?;
            if cont != target {
                // 바로 앞 소리와 가장 비슷하게 이어지는 위치 찾기 (굵게 → 촘촘히)
                let m = |x: &Fr| x[0] + x[1];
                let rm: Vec<f32> = r.iter().map(m).collect();
                let sm: Vec<f32> = seg.iter().map(m).collect();
                let score = |d: usize, st: usize| {
                    let (mut c, mut e) = (0f32, 1e-6f32);
                    let mut i = 0;
                    while i < h {
                        c += rm[i] * sm[d + i];
                        e += sm[d + i] * sm[d + i];
                        i += st;
                    }
                    c / e.sqrt()
                };
                let (mut best, mut bd) = (f32::MIN, s as usize);
                let mut d = 0;
                while d <= 2 * s as usize {
                    let v = score(d, 5);
                    if v > best {
                        best = v;
                        bd = d;
                    }
                    d += 3;
                }
                best = f32::MIN;
                let c = bd;
                for d in c.saturating_sub(3)..=(c + 3).min(2 * s as usize) {
                    let v = score(d, 1);
                    if v > best {
                        best = v;
                        bd = d;
                    }
                }
                // 소리가 없는 곳에서는 원래 위치 유지
                if best.abs() < 1e-5 {
                    bd = s as usize;
                }
                p = target - s + bd as i64;
            }
            let o = (p - (target - s)) as usize;
            for i in 0..h {
                let w = self.win[i];
                self.buf.push([0, 1].map(|c| r[i][c] * (1.0 - w) + seg[o + i][c] * w));
            }
            self.prev = p;
            self.k += 1;
        }
        Ok(())
    }

    fn read(&mut self, src: &mut Source, out: &mut [Fr]) -> Result<(), String> {
        if (self.q - 1.0).abs() < 1e-6 {
            self.fill(src, self.pos + out.len() as i64)?;
            let o = (self.pos - self.base) as usize;
            out.copy_from_slice(&self.buf[o..o + out.len()]);
        } else {
            let fc = (1.0 / self.q).min(1.0) * 0.97;
            let half = ZC as f64 / fc;
            let last = ((self.pos + out.len() as i64) as f64 * self.q + half).ceil() as i64 + 2;
            self.fill(src, last)?;
            for (i, f) in out.iter_mut().enumerate() {
                let p = (self.pos + i as i64) as f64 * self.q;
                let (a, b) = ((p - half).ceil() as i64, (p + half).floor() as i64);
                let (mut l, mut r) = (0f32, 0f32);
                let step = fc * PH as f64;
                for n in a..=b {
                    let x = (p - n as f64).abs() * step;
                    let j = x as usize;
                    if j >= ZC * PH {
                        continue;
                    }
                    let t = (x - j as f64) as f32;
                    let h = self.table[j] * (1.0 - t) + self.table[j + 1] * t;
                    let v = self.buf[(n - self.base) as usize];
                    l += v[0] * h;
                    r += v[1] * h;
                }
                *f = [l * fc as f32, r * fc as f32];
            }
        }
        self.pos += out.len() as i64;
        // 지나간 부분 버리기
        let fc = (1.0 / self.q).min(1.0) * 0.97;
        let need = (self.pos as f64 * self.q - ZC as f64 / fc).floor() as i64 - 2;
        let drop = (need - self.base).clamp(0, self.buf.len() as i64);
        if drop > 65536 {
            self.buf.drain(..drop as usize);
            self.base += drop;
        }
        Ok(())
    }
}

/// 처음에서 끝으로 가며 속도와 음높이를 서서히 바꾼 소리. speed: (처음, 끝) 배율, semi: (처음, 끝) 반음
pub fn slide(clip: &ClipSpec, speed: (f64, f64), semi: (f64, f64)) -> Result<Vec<Fr>, String> {
    let s = ClipSpec { fx: vec![], norm: "off".into(), gain: 0.0, fade_in: 0.0, fade_out: 0.0, tail: false, loop_ms: 0.0, ..clip.clone() };
    let mut r = ClipRender::make(&s, 0, 1.0, false, false)?;
    let sr = s.rate as f64;
    let len = r.total();
    if len as f64 > sr * 900.0 {
        return Err("TOO_LONG".into());
    }
    let mut x = vec![[0f32; 2]; len as usize];
    let mut at = 0;
    while at < x.len() {
        match r.pull(&mut x[at..])? {
            0 => break,
            n => at += n,
        }
    }
    let v = |u: f64| speed.0 * (speed.1 / speed.0).powf(u.clamp(0.0, 1.0));
    let p = |u: f64| 2f64.powf((semi.0 + (semi.1 - semi.0) * u.clamp(0.0, 1.0)) / 12.0);
    // 1) 길이를 속도/음높이 배율로 늘이고, 2) 음높이만큼 빠르게 읽음
    let hop = (sr * 0.028) as usize;
    let seek = (sr * 0.014) as i64;
    let get = |i: i64| if i >= 0 && i < len { x[i as usize] } else { [0.0; 2] };
    let mono = |i: i64| get(i)[0] + get(i)[1];
    let mut y: Vec<Fr> = vec![];
    let mut map = vec![0f64]; // 조각마다의 원본 위치
    let (mut to, mut prev) = (0f64, -(hop as i64));
    while to < len as f64 + hop as f64 * 2.0 {
        let u = to / len as f64;
        let cont = prev + hop as i64;
        let want = to.round() as i64;
        let mut best = (f32::MIN, want);
        if cont != want {
            let score = |c: i64, st: usize| {
                let (mut a, mut e) = (0f32, 1e-6f32);
                for i in (0..hop as i64).step_by(st) {
                    let q = mono(c + i);
                    a += mono(cont + i) * q;
                    e += q * q;
                }
                a / e.sqrt()
            };
            for d in (-seek..=seek).step_by(3) {
                let s = score(want + d, 5);
                if s > best.0 {
                    best = (s, want + d);
                }
            }
            if best.0.abs() < 1e-5 {
                best.1 = want;
            }
        }
        for i in 0..hop {
            let w = 0.5 - 0.5 * (std::f32::consts::PI * (i as f32 + 0.5) / hop as f32).cos();
            let (a, b) = (get(cont + i as i64), get(best.1 + i as i64));
            y.push([a[0] * (1.0 - w) + b[0] * w, a[1] * (1.0 - w) + b[1] * w]);
        }
        prev = best.1;
        to += hop as f64 * v(u) / p(u);
        map.push(to);
    }
    let mut out = vec![];
    let mut q = 0f64;
    let half = ZC as f64;
    let table = Stretch::new(sr, 1.0, 1.0, 0, false).table;
    loop {
        let k = q / hop as f64;
        let i = k as usize;
        if i + 1 >= map.len() {
            break;
        }
        let src = map[i] + (map[i + 1] - map[i]) * (k - i as f64);
        if src >= len as f64 {
            break;
        }
        let rate = p(src / len as f64);
        let fc = (1.0 / rate).min(1.0) * 0.97;
        let (a, b) = ((q - half / fc).ceil() as i64, (q + half / fc).floor() as i64);
        let mut o = [0f64; 2];
        for n in a.max(0)..=b.min(y.len() as i64 - 1) {
            let z = (q - n as f64).abs() * fc * PH as f64;
            let j = z as usize;
            if j < ZC * PH {
                let h = (table[j] + (table[j + 1] - table[j]) * (z - j as f64) as f32) as f64;
                o[0] += y[n as usize][0] as f64 * h;
                o[1] += y[n as usize][1] as f64 * h;
            }
        }
        out.push([(o[0] * fc) as f32, (o[1] * fc) as f32]);
        q += rate;
    }
    Ok(out)
}

// ---------- 효과 체인 ----------
struct Chain {
    fx: Vec<Box<dyn Fx>>,
    old: Option<Vec<Box<dyn Fx>>>, // 설정을 바꾼 직후 부드럽게 넘어가기 위한 이전 상태
}
impl Chain {
    fn process(&mut self, b: &mut [Fr]) {
        if let Some(mut old) = self.old.take() {
            let mut prev = b.to_vec();
            old.iter_mut().for_each(|f| f.process(&mut prev));
            self.fx.iter_mut().for_each(|f| f.process(b));
            let n = b.len() as f32;
            for (i, (x, p)) in b.iter_mut().zip(&prev).enumerate() {
                let t = i as f32 / n;
                x[0] = p[0] * (1.0 - t) + x[0] * t;
                x[1] = p[1] * (1.0 - t) + x[1] * t;
            }
        } else {
            self.fx.iter_mut().for_each(|f| f.process(b));
        }
    }
    fn latency(&self) -> usize {
        self.fx.iter().map(|f| f.latency()).sum()
    }
}

static NOISE: LazyLock<Mutex<HashMap<String, Vec<f32>>>> = LazyLock::new(Default::default);

/// 앞 단계까지의 소리를 미리 재 둠: 잡음 프로필, 평균, 최대 크기 (같은 조건이면 재사용)
fn look_for(s: &ClipSpec, i: usize) -> Result<Vec<f32>, String> {
    let fx = &s.fx[i];
    let region = match (fx.p.get("na"), fx.p.get("nb")) {
        (Some(a), Some(b)) if b - a > 0.05 => Some((*a, *b)),
        _ => None,
    };
    let mut c = ClipSpec { fx: s.fx[..i].to_vec(), norm: "off".into(), gain: 0.0, fade_in: 0.0, fade_out: 0.0, tail: false, loop_ms: 0.0, ..s.clone() };
    if let Some((a, b)) = region {
        c.ranges = vec![Range { a, b, g: 1.0 }];
        c.reverse = false;
    }
    let key = format!("{}{}", fx.t, serde_json::to_string(&c).unwrap_or_default());
    if let Some(v) = NOISE.lock().unwrap().get(&key) {
        return Ok(v.clone());
    }
    let mut r = ClipRender::new(&c, 0, 1.0, false)?;
    let n = r.total().min(s.rate as i64 * 90) as usize;
    let mut x = vec![[0f32; 2]; n];
    let mut at = 0;
    while at < n {
        let m = (n - at).min(8192);
        let g = r.pull(&mut x[at..at + m])?;
        if g == 0 {
            break;
        }
        at += g;
    }
    let p = if fx.t == "denoise" { dsp::noise_profile(&x[..at], region.is_none()) } else { extra::look(&fx.t, &x[..at]) };
    let mut cache = NOISE.lock().unwrap();
    if cache.len() > 64 {
        cache.clear();
    }
    cache.insert(key, p.clone());
    Ok(p)
}

fn build_chain(s: &ClipSpec) -> Result<Vec<Box<dyn Fx>>, String> {
    let mut v = vec![];
    for (i, f) in s.fx.iter().enumerate() {
        let look = if extra::needs_look(&f.t) { Some(look_for(s, i)?) } else { None };
        v.extend(dsp::build(f, s.rate as f64, look));
    }
    Ok(v)
}

fn tail_frames(s: &ClipSpec) -> i64 {
    if !s.tail || s.loop_ms > 0.0 || s.fade_out > 0.0 {
        return 0; // 페이드아웃이 있으면 정확히 끝에서 조용해지도록 꼬리를 붙이지 않음
    }
    let t: f64 = s.fx.iter().map(dsp::tail_secs).sum();
    (t.min(20.0) * s.rate as f64) as i64
}

fn rates(s: &ClipSpec) -> (f64, f64, f64) {
    let speed = s.speed.clamp(0.005, 8.0);
    let p = 2f64.powf(s.pitch.clamp(-36.0, 36.0) / 12.0);
    let q = if s.keep_pitch { p } else { p * speed };
    (speed, speed / q, q)
}

/// 페이드 곡선: x 0(가장 작게) → 1(원래대로). src/app/model.js의 fadeShape와 같아야 함
fn fade_shape(curve: &str, x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    match curve {
        "linear" => x,
        "exp" => x * x * x,
        "log" => 1.0 - (1.0 - x).powi(3),
        "s" | "studio" => 0.5 - 0.5 * (std::f64::consts::PI * x).cos(),
        _ => (x * std::f64::consts::FRAC_PI_2).sin(),
    }
}

// ---------- 클립 하나 ----------
pub struct ClipRender {
    spec: ClipSpec,
    src: Source,
    st: Option<Stretch>,
    chain: Chain,
    lim: Option<Limiter>,
    body: i64,
    total: i64,
    pos: i64,  // 다음 출력 위치
    rpos: i64, // 다음 읽을 위치 (지연 보정 때문에 pos보다 앞섬)
    gain: f32,
    gcur: f32,
    endless: bool,
    dim: Option<Biquad>, // 스튜디오 페이드: 작아지면서 고음도 함께 빠짐
}
impl ClipRender {
    /// norm_gain: 음량 맞추기로 정해진 배율. endless: 루프를 끝없이 이어서 냄
    pub fn new(s: &ClipSpec, start: i64, norm_gain: f64, endless: bool) -> Result<Self, String> {
        Self::make(s, start, norm_gain, endless, true)
    }
    fn make(s: &ClipSpec, start: i64, norm_gain: f64, endless: bool, limit: bool) -> Result<Self, String> {
        let src = Source::new(s)?;
        let (speed, tempo, q) = rates(s);
        let body = ((src.len as f64 / speed).round() as i64).max(1);
        let total = body + tail_frames(s);
        let chain = Chain { fx: build_chain(s)?, old: None };
        let looped = s.loop_ms > 0.0;
        let sr = s.rate as f64;
        let lim = if limit { Self::limiter(s) } else { None };
        // 루프: 울림이 이미 이어지고 있던 것처럼 앞부분을 미리 돌려 둠
        let pre = if looped && !s.fx.is_empty() {
            (s.fx.iter().map(dsp::tail_secs).sum::<f64>().clamp(0.1, 8.0) * sr) as i64
        } else {
            0
        };
        // 리미터도 미리 돌려 둬야 루프 이음매에서 음량이 튀지 않음
        let warm = if looped && lim.is_some() { (0.5 * sr) as i64 } else { 0 };
        let start = start.clamp(0, total);
        let g = (norm_gain * db(s.gain)) as f32;
        let mut c = ClipRender {
            spec: s.clone(),
            src,
            st: if (tempo - 1.0).abs() > 1e-6 || (q - 1.0).abs() > 1e-6 {
                Some(Stretch::new(sr, tempo, q, start - pre - warm, s.smear))
            } else {
                None
            },
            chain,
            lim,
            body,
            total,
            pos: start,
            rpos: start - pre - warm,
            gain: g,
            gcur: g,
            endless: endless && looped,
            dim: None,
        };
        let mut skip = pre as usize + c.chain.latency();
        let mut t = vec![[0f32; 2]; 4096];
        while skip > 0 {
            let n = skip.min(t.len());
            c.input(&mut t[..n])?;
            c.chain.process(&mut t[..n]);
            skip -= n;
        }
        // 리미터 지연만큼 미리 채움 (페이드·음량이 적용된 소리로)
        if let Some(mut l) = c.lim.take() {
            let mut t = vec![[0f32; 2]; warm as usize + l.latency()];
            let at = c.pos - warm;
            c.stage(&mut t, at)?;
            l.process(&mut t);
            c.lim = Some(l);
        }
        Ok(c)
    }

    fn limiter(s: &ClipSpec) -> Option<Limiter> {
        let (_, tempo, q) = rates(s);
        let plain = s.fx.is_empty()
            && s.gain <= 0.0
            && s.norm == "off"
            && (tempo - 1.0).abs() < 1e-6
            && (q - 1.0).abs() < 1e-6
            && s.loop_ms <= 0.0
            && s.ranges.iter().all(|r| r.g <= 1.0);
        if plain {
            return None;
        }
        Some(Limiter::new(s.rate as f64, if s.norm == "lufs" { db(-1.0) } else { 0.9999 }))
    }

    /// 편집·속도까지 적용된 소리
    fn input(&mut self, b: &mut [Fr]) -> Result<(), String> {
        let looped = self.src.looped;
        match &mut self.st {
            Some(st) => st.read(&mut self.src, b)?,
            None => self.src.read(self.rpos, b)?,
        }
        if !looped {
            for (i, f) in b.iter_mut().enumerate() {
                let p = self.rpos + i as i64;
                if p >= self.body || p < 0 {
                    *f = [0.0; 2];
                }
            }
        }
        self.rpos += b.len() as i64;
        Ok(())
    }

    /// 리미터 앞까지: 효과 + 음량 + 페이드. at = 이 블록의 출력 위치
    fn stage(&mut self, b: &mut [Fr], at: i64) -> Result<(), String> {
        self.input(b)?;
        self.chain.process(b);
        let r = self.spec.rate as f64;
        let looped = self.src.looped;
        let (fi, fo) = if looped { (0.0, 0.0) } else { (self.spec.fade_in * r, self.spec.fade_out * r) };
        let step = (self.gain - self.gcur) / b.len() as f32;
        let (curve, low) = (self.spec.curve.as_str(), self.spec.low.clamp(0.0, 1.0));
        for (i, f) in b.iter_mut().enumerate() {
            self.gcur += step;
            let mut g = self.gcur as f64;
            let p = (at + i as i64) as f64;
            if fi > 0.0 && p < fi {
                g *= low + (1.0 - low) * fade_shape(curve, p.max(0.0) / fi);
            }
            if fo > 0.0 {
                let left = self.total as f64 - p;
                if left < fo {
                    let x = left.max(0.0) / fo;
                    g *= low + (1.0 - low) * fade_shape(curve, x);
                    if curve == "studio" {
                        let q = Biquad::lowpass(r, 200.0 * 90f64.powf(x), 0.7);
                        let d = self.dim.get_or_insert(q);
                        if i % 32 == 0 {
                            d.coef(q);
                        }
                        let k = ((1.0 - x) * 8.0).min(1.0) as f32; // 시작할 때 소리가 갑자기 바뀌지 않게
                        for c in 0..2 {
                            f[c] += (d.tick(c, f[c] as f64) as f32 - f[c]) * k;
                        }
                    }
                }
            }
            f[0] *= g as f32;
            f[1] *= g as f32;
        }
        self.gcur = self.gain;
        Ok(())
    }
}
impl Render for ClipRender {
    fn total(&self) -> i64 {
        self.total
    }
    fn pos(&self) -> i64 {
        if self.endless {
            self.pos % self.total
        } else {
            self.pos
        }
    }
    fn pull(&mut self, out: &mut [Fr]) -> Result<usize, String> {
        let left = if self.endless { i64::MAX } else { self.total - self.pos };
        let n = (out.len() as i64).min(left).max(0) as usize;
        if n == 0 {
            return Ok(0);
        }
        let b = &mut out[..n];
        let at = self.pos + self.lim.as_ref().map(|l| l.latency() as i64).unwrap_or(0);
        self.stage(b, at)?;
        if let Some(l) = &mut self.lim {
            l.process(b);
        }
        self.pos += n as i64;
        Ok(n)
    }
    fn update(&mut self, s: &Spec, norm_gain: f64) -> bool {
        let Spec::Clip { clip: s } = s else { return false };
        let o = &self.spec;
        let same_src = o.pcm == s.pcm
            && o.ranges == s.ranges
            && o.reverse == s.reverse
            && o.speed == s.speed
            && o.pitch == s.pitch
            && o.keep_pitch == s.keep_pitch
            && o.smear == s.smear
            && o.fix == s.fix
            && o.loop_ms == s.loop_ms;
        // 지연이 있는 효과(잡음 제거 등)를 넣고 빼거나 순서를 바꾸면 처음부터 다시
        let kinds = |v: &[FxSpec]| v.iter().map(|f| f.t.clone()).collect::<Vec<_>>();
        let lat = |v: &[FxSpec]| v.iter().filter(|f| extra::is_late(&f.t)).count();
        if !same_src || Self::limiter(s).is_some() != self.lim.is_some() || o.norm != s.norm {
            return false;
        }
        if o.fx != s.fx {
            let region = |v: &[FxSpec]| {
                v.iter().filter(|f| f.t == "denoise").map(|f| (f.p.get("na").copied(), f.p.get("nb").copied())).collect::<Vec<_>>()
            };
            if kinds(&o.fx) == kinds(&s.fx) && region(&o.fx) == region(&s.fx) {
                let old = self.chain.fx.iter().map(|f| f.boxed()).collect();
                for (f, p) in self.chain.fx.iter_mut().zip(&s.fx) {
                    f.set(p);
                }
                self.chain.old = Some(old);
            } else if lat(&o.fx) == 0 && lat(&s.fx) == 0 {
                let Ok(fx) = build_chain(s) else { return false };
                self.chain.old = Some(std::mem::replace(&mut self.chain.fx, fx));
            } else {
                return false;
            }
        }
        self.gain = (norm_gain * db(s.gain)) as f32;
        self.spec = s.clone();
        self.total = self.body + tail_frames(s);
        true
    }
}

// ---------- 타임라인 (여러 클립) ----------
struct Live {
    it: MixItem,
    ng: f64,
    st: i64,
    len: i64,
    r: Option<ClipRender>,
    ramp: Option<(i64, bool)>, // 재생 중에 바뀐 클립: (바뀐 위치, true = 서서히 나타남 / false = 서서히 사라짐)
    duck: Option<f64>, // 지금 줄이고 있는 배율
}
/// 점들을 직선으로 이은 값
fn line_at(p: &[(f64, f64)], x: f64) -> f64 {
    let i = p.partition_point(|q| q.0 <= x);
    if i == 0 {
        return p.first().map_or(0.0, |q| q.1);
    }
    if i == p.len() {
        return p[i - 1].1;
    }
    let (a, b) = (p[i - 1], p[i]);
    a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0).max(1e-9)
}
const RAMP: i64 = 960;

struct MixRender {
    items: Vec<Live>,
    rate: f64,
    off: i64, // 들려줄 부분 [off, end)
    end: i64,
    edge: (i64, i64), // 일부만 들려줄 때 양 끝의 '틱' 소리 방지
    cut: bool,        // end에서 잘라 냄
    pos: i64,         // 다음에 만들 위치 (리미터 지연만큼 앞섬)
    lim: Limiter,
    ceil: f64,
    gain: f32,
    tmp: Vec<Fr>,
}
fn mix_ceil(m: &MixSpec) -> f64 {
    if m.norm == "lufs" {
        db(-1.0)
    } else {
        0.9999
    }
}
impl MixRender {
    /// 클립 배치와 전체 길이
    fn place(m: &MixSpec) -> Result<(Vec<Live>, i64), String> {
        let r = m.rate as f64;
        let mut v = Vec::with_capacity(m.items.len());
        let mut total = 0;
        for it in &m.items {
            if it.clip.rate != m.rate {
                return Err(format!("rate mismatch {} != {}", it.clip.rate, m.rate));
            }
            let (body, tail) = clip_len(&it.clip)?;
            let len = if it.x_out > 0.0 { body } else { body + tail };
            let st = (it.start * r).round().max(0.0) as i64;
            total = total.max(st + if m.loop_ms > 0.0 { body } else { len });
            v.push(Live { it: it.clone(), ng: norm_gain(&it.clip)?, st, len, r: None, ramp: None, duck: None });
        }
        Ok((v, total.max(1)))
    }
    /// (off, end, edge, cut)
    fn window(m: &MixSpec, total: i64) -> (i64, i64, (i64, i64), bool) {
        let r = m.rate as f64;
        let off = ((m.from * r).round() as i64).clamp(0, total - 1);
        let end = m.to.map(|t| ((t * r).round() as i64).clamp(off + 1, total)).unwrap_or(total);
        let e = |on: bool, ms: f64| if on && m.loop_ms <= 0.0 { ((ms / 1000.0 * r) as i64).min((end - off) / 4) } else { 0 };
        (off, end, (e(off > 0, 1.0), e(end < total, 3.0)), end < total || m.loop_ms > 0.0)
    }
    fn new(m: &MixSpec, start: i64, gain: f64, ceil: f64) -> Result<Self, String> {
        let (items, total) = Self::place(m)?;
        let (off, end, edge, cut) = Self::window(m, total);
        let mut x = MixRender {
            items,
            rate: m.rate as f64,
            off,
            end,
            edge,
            cut,
            pos: off + start.clamp(0, end - off),
            lim: Limiter::new(m.rate as f64, ceil),
            ceil,
            gain: gain as f32,
            tmp: vec![],
        };
        let mut t = vec![[0f32; 2]; x.lim.latency()];
        x.sum(&mut t)?;
        x.lim.process(&mut t);
        Ok(x)
    }
    fn sum(&mut self, out: &mut [Fr]) -> Result<(), String> {
        out.fill([0.0; 2]);
        let (a, b) = (self.pos, self.pos + out.len() as i64);
        for l in self.items.iter_mut() {
            let (x, y) = (l.st.max(a), (l.st + l.len).min(b));
            if x >= y {
                continue;
            }
            if l.r.is_none() {
                l.r = Some(ClipRender::new(&l.it.clip, x - l.st, l.ng, false)?);
            }
            self.tmp.clear();
            self.tmp.resize((y - x) as usize, [0.0; 2]);
            let n = l.r.as_mut().unwrap().pull(&mut self.tmp)?;
            let (xi, xo) = (l.it.x_in * self.rate, l.it.x_out * self.rate);
            for i in 0..n {
                let p = (x - l.st) as f64 + i as f64;
                let mut g = 1.0;
                if p < xi {
                    g *= (p / xi * std::f64::consts::FRAC_PI_2).sin();
                }
                let left = l.len as f64 - p;
                if left < xo {
                    g *= (left / xo * std::f64::consts::FRAC_PI_2).sin();
                }
                if !l.it.duck.is_empty() || l.duck.is_some() {
                    let want = if l.it.duck.is_empty() { 1.0 } else { db(line_at(&l.it.duck, p / self.rate)) };
                    let now = l.duck.unwrap_or(want);
                    let max = 1.0 / (0.01 * self.rate); // 재생 중에 배치가 바뀌어도 튀지 않게
                    let v = now + (want - now).clamp(-max, max);
                    l.duck = Some(v);
                    g *= v;
                }
                if let Some((at, up)) = l.ramp {
                    let t = ((x + i as i64 - at) as f64 / RAMP as f64).clamp(0.0, 1.0);
                    g *= if up { t } else { 1.0 - t };
                }
                let o = &mut out[(x - a) as usize + i];
                o[0] += self.tmp[i][0] * g as f32 * self.gain;
                o[1] += self.tmp[i][1] * g as f32 * self.gain;
            }
            if y == l.st + l.len {
                l.r = None;
            }
        }
        self.items.retain(|l| !matches!(l.ramp, Some((at, false)) if b >= at + RAMP));
        if self.edge.0 > 0 && a < self.off + self.edge.0 || self.cut && b > self.end - self.edge.1 {
            for (i, f) in out.iter_mut().enumerate() {
                let p = a + i as i64;
                let mut g = 1.0;
                if p < self.off + self.edge.0 {
                    g *= (p - self.off) as f32 / self.edge.0 as f32;
                }
                if self.cut && p >= self.end - self.edge.1 {
                    g *= if p >= self.end { 0.0 } else { (self.end - p) as f32 / (self.edge.1 + 1) as f32 };
                }
                f[0] *= g;
                f[1] *= g;
            }
        }
        self.pos = b;
        Ok(())
    }
}
impl Render for MixRender {
    fn total(&self) -> i64 {
        self.end - self.off
    }
    fn pos(&self) -> i64 {
        self.pos - self.lim.latency() as i64 - self.off
    }
    fn pull(&mut self, out: &mut [Fr]) -> Result<usize, String> {
        let cur = self.pos - self.lim.latency() as i64;
        let n = (out.len() as i64).min(self.end - cur).max(0) as usize;
        if n == 0 {
            return Ok(0);
        }
        self.sum(&mut out[..n])?;
        self.lim.process(&mut out[..n]);
        Ok(n)
    }
    /// 재생하면서 편집: 그대로인 클립은 계속 이어지고, 바뀐 클립만 짧게 겹쳐 넘어감
    fn update(&mut self, s: &Spec, gain: f64) -> bool {
        let Spec::Mix(m) = s else { return false };
        if m.rate as f64 != self.rate || m.loop_ms > 0.0 || mix_ceil(m) != self.ceil {
            return false;
        }
        let Ok((mut items, total)) = Self::place(m) else { return false };
        let (off, end, edge, cut) = Self::window(m, total);
        let cur = self.pos - self.lim.latency() as i64;
        if cur < off || cur >= end {
            return false;
        }
        let mut old = std::mem::take(&mut self.items);
        let alive = |o: &Live| !matches!(o.ramp, Some((_, false)));
        for n in items.iter_mut() {
            let i = old.iter().position(|o| alive(o) && o.st == n.st && o.it.clip == n.it.clip).or_else(|| {
                old.iter().position(|o| {
                    alive(o) && o.st == n.st && o.it.clip.pcm == n.it.clip.pcm && o.it.clip.ranges[0].a == n.it.clip.ranges[0].a
                })
            });
            if let Some(i) = i {
                let same = old[i].it.clip == n.it.clip;
                let ok = match old[i].r.as_mut() {
                    Some(r) => same || r.update(&Spec::Clip { clip: n.it.clip.clone() }, n.ng),
                    None => false,
                };
                if ok {
                    let mut o = old.swap_remove(i);
                    n.r = o.r.take();
                    n.ramp = o.ramp;
                    n.duck = o.duck;
                }
            }
            if n.r.is_none() && n.st < self.pos && n.st + n.len > self.pos {
                n.ramp = Some((self.pos, true));
            }
        }
        for mut o in old {
            if o.r.is_some() {
                if alive(&o) {
                    o.ramp = Some((self.pos, false));
                }
                items.push(o);
            }
        }
        self.items = items;
        (self.off, self.end, self.edge, self.cut) = (off, end, edge, cut);
        self.gain = gain as f32;
        true
    }
}

/// 끝과 처음을 겹쳐 매끄럽게 반복되는 소리
struct LoopRender {
    m: MixSpec,
    gain: f64,
    inner: MixRender,
    tail: Vec<Fr>, // 끝부분 (처음과 겹칠 소리)
    len: i64,
    pos: i64,
    endless: bool,
}
impl LoopRender {
    fn new(m: &MixSpec, start: i64, gain: f64, ceil: f64, endless: bool) -> Result<Self, String> {
        let full = {
            let (_, total) = MixRender::place(m)?;
            let (off, end, ..) = MixRender::window(m, total);
            end - off
        };
        let lx = ((m.loop_ms / 1000.0 * m.rate as f64) as i64).clamp(0, full / 2);
        let len = full - lx;
        let mut tail = vec![[0f32; 2]; lx as usize];
        let mut r = MixRender::new(m, len, gain, ceil)?;
        let mut at = 0;
        while at < tail.len() {
            let n = r.pull(&mut tail[at..])?;
            if n == 0 {
                break;
            }
            at += n;
        }
        let pos = start.clamp(0, len);
        Ok(LoopRender { m: m.clone(), gain, inner: MixRender::new(m, pos, gain, ceil)?, tail, len, pos, endless })
    }
}
impl Render for LoopRender {
    fn total(&self) -> i64 {
        self.len
    }
    fn pos(&self) -> i64 {
        self.pos
    }
    fn pull(&mut self, out: &mut [Fr]) -> Result<usize, String> {
        let mut at = 0;
        while at < out.len() {
            if self.pos >= self.len {
                if !self.endless {
                    break;
                }
                self.inner = MixRender::new(&self.m, 0, self.gain, self.inner.ceil)?;
                self.pos = 0;
            }
            let n = ((self.len - self.pos) as usize).min(out.len() - at);
            let n = self.inner.pull(&mut out[at..at + n])?;
            if n == 0 {
                break;
            }
            let lx = self.tail.len() as i64;
            for i in 0..n {
                let p = self.pos + i as i64;
                if p >= lx {
                    break;
                }
                let ph = p as f32 / lx as f32 * std::f32::consts::FRAC_PI_2;
                for c in 0..2 {
                    out[at + i][c] = out[at + i][c] * ph.sin() + self.tail[p as usize][c] * ph.cos();
                }
            }
            self.pos += n as i64;
            at += n;
        }
        Ok(at)
    }
}
// ---------- 길이 / 음량 분석 ----------
/// (본문, 꼬리) 길이 — 출력 샘플 기준
pub fn clip_len(s: &ClipSpec) -> Result<(i64, i64), String> {
    let (_, out, lx) = Source::layout(s)?;
    let (speed, ..) = rates(s);
    Ok(((((out - lx) as f64 / speed).round() as i64).max(1), tail_frames(s)))
}

static MEASURED: LazyLock<Mutex<HashMap<String, (f64, f64)>>> = LazyLock::new(Default::default);

fn drain_into(r: &mut dyn Render, l: &mut Loudness) -> Result<(), String> {
    let mut b = vec![[0f32; 2]; 8192];
    loop {
        let n = r.pull(&mut b)?;
        if n == 0 {
            return Ok(());
        }
        l.add(&b[..n]);
    }
}

fn cached(key: String, f: impl FnOnce() -> Result<(f64, f64), String>) -> Result<(f64, f64), String> {
    if let Some(v) = MEASURED.lock().unwrap().get(&key) {
        return Ok(*v);
    }
    let v = f()?;
    let mut c = MEASURED.lock().unwrap();
    if c.len() > 500 {
        c.clear();
    }
    c.insert(key, v);
    Ok(v)
}

/// 효과까지 적용한 소리의 (최대 피크 dBFS, 라우드니스 LUFS)
pub fn measure(s: &ClipSpec) -> Result<(f64, f64), String> {
    let c = ClipSpec { norm: "off".into(), gain: 0.0, fade_in: 0.0, fade_out: 0.0, tail: false, ..s.clone() };
    cached(serde_json::to_string(&c).unwrap_or_default(), || {
        // 리미터 앞의 진짜 피크를 잼
        let mut r = ClipRender::make(&c, 0, 1.0, false, false)?;
        let mut l = Loudness::new(c.rate as f64);
        drain_into(&mut r, &mut l)?;
        Ok((20.0 * (l.peak as f64 + 1e-9).log10(), l.lufs()))
    })
}

fn norm_gain_from(norm: &str, target: f64, m: (f64, f64)) -> f64 {
    let g = match norm {
        "peak" => target - m.0,
        "lufs" => target - m.1,
        _ => 0.0,
    };
    if m.0 < -90.0 {
        1.0 // 무음
    } else {
        db(g.clamp(-60.0, 48.0))
    }
}

pub fn norm_gain(s: &ClipSpec) -> Result<f64, String> {
    if s.norm != "peak" && s.norm != "lufs" {
        return Ok(1.0);
    }
    Ok(norm_gain_from(&s.norm, s.norm_target, measure(s)?))
}

pub fn spec_rate(s: &Spec) -> u32 {
    match s {
        Spec::Clip { clip } => clip.rate,
        Spec::Mix(m) => m.rate,
    }
}

pub fn spec_gain(s: &Spec) -> Result<f64, String> {
    match s {
        Spec::Clip { clip } => norm_gain(clip),
        Spec::Mix(m) => {
            if m.norm != "peak" && m.norm != "lufs" {
                return Ok(1.0);
            }
            let q = MixSpec { norm: "off".into(), target: 0.0, ..m.clone() };
            let r = cached(format!("{q:?}"), || {
                let mut r = MixRender::new(&q, 0, 1.0, 1000.0)?;
                let mut l = Loudness::new(q.rate as f64);
                drain_into(&mut r, &mut l)?;
                Ok((20.0 * (l.peak as f64 + 1e-9).log10(), l.lufs()))
            })?;
            Ok(norm_gain_from(&m.norm, m.target, r))
        }
    }
}

/// endless: 매끄러운 반복(loop_ms)이면 끝없이 이어서 냄
pub fn open(s: &Spec, start: i64, gain: f64, endless: bool) -> Result<Box<dyn Render>, String> {
    Ok(match s {
        Spec::Clip { clip } => Box::new(ClipRender::new(clip, start, gain, endless)?),
        Spec::Mix(m) if m.loop_ms > 0.0 => Box::new(LoopRender::new(m, start, gain, mix_ceil(m), endless)?),
        Spec::Mix(m) => Box::new(MixRender::new(m, start, gain, mix_ceil(m))?),
    })
}
pub fn is_loop(s: &Spec) -> bool {
    match s {
        Spec::Clip { clip } => clip.loop_ms > 0.0,
        Spec::Mix(m) => m.loop_ms > 0.0,
    }
}
// ---------- 테스트 ----------
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    const R: f64 = 48000.0;

    fn write(name: &str, n: usize, f: impl Fn(f64) -> f64) -> ClipSpec {
        // 실행할 때마다 쌓이지 않게 항상 같은 자리(target)에 덮어씀. 테스트끼리는 스레드 이름으로 구분
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-pcm");
        std::fs::create_dir_all(&dir).unwrap();
        let test = std::thread::current().name().unwrap_or("main").replace("::", "-");
        let p = dir.join(format!("{test}-{name}.pcm"));
        let mut v = Vec::with_capacity(n * 8);
        for i in 0..n {
            let x = f(i as f64 / R) as f32;
            v.extend(x.to_le_bytes());
            v.extend(x.to_le_bytes());
        }
        std::fs::write(&p, v).unwrap();
        ClipSpec {
            pcm: p.to_string_lossy().into(),
            frames: n as i64,
            ranges: vec![Range { a: 0.0, b: n as f64 / R, g: 1.0 }],
            ..Default::default()
        }
    }
    fn all(s: &ClipSpec) -> Vec<Fr> {
        let sp = Spec::Clip { clip: s.clone() };
        let mut r = open(&sp, 0, spec_gain(&sp).unwrap(), false).unwrap();
        collect(&mut *r)
    }
    fn collect(r: &mut dyn Render) -> Vec<Fr> {
        let mut out = vec![];
        let mut b = vec![[0f32; 2]; 1777];
        loop {
            let n = r.pull(&mut b).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&b[..n]);
        }
        out
    }
    fn sine(f: f64) -> impl Fn(f64) -> f64 {
        move |t| 0.5 * (2.0 * std::f64::consts::PI * f * t).sin()
    }
    fn freq(x: &[Fr]) -> f64 {
        let v = &x[x.len() / 4..x.len() * 3 / 4];
        let c = v.windows(2).filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0).count();
        c as f64 / (v.len() as f64 / R)
    }
    fn rms(x: &[Fr]) -> f64 {
        (x.iter().map(|f| (f[0] as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }
    fn fx(t: &str, p: &[(&str, f64)]) -> FxSpec {
        FxSpec { t: t.into(), p: p.iter().map(|(k, v)| (k.to_string(), *v)).collect::<BTreeMap<_, _>>() }
    }

    #[test]
    fn passthrough_is_exact() {
        let s = write("pass", 50000, sine(440.0));
        let o = all(&s);
        assert_eq!(o.len(), 50000);
        for (i, f) in o.iter().enumerate() {
            assert_eq!(f[0], sine(440.0)(i as f64 / R) as f32, "{i}");
        }
    }

    #[test]
    fn cuts_join_without_clicks() {
        let mut s = write("cut", 96000, sine(100.0));
        s.ranges = vec![Range { a: 0.1, b: 0.5033, g: 1.0 }, Range { a: 1.0071, b: 1.5, g: 1.0 }];
        let o = all(&s);
        assert_eq!(o.len(), ((0.5033f64 * R).round() - 4800.0 + 72000.0 - (1.0071f64 * R).round()) as usize);
        let step = o.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
        assert!(step < 0.02, "틱 소리: {step}");
    }

    #[test]
    fn muted_range_is_silent() {
        let mut s = write("mute", 96000, sine(300.0));
        s.ranges = vec![Range { a: 0.0, b: 0.5, g: 1.0 }, Range { a: 0.5, b: 1.0, g: 0.0 }, Range { a: 1.0, b: 2.0, g: 1.0 }];
        let o = all(&s);
        assert_eq!(o.len(), 96000);
        assert!(rms(&o[24500..47000]) < 1e-9);
        assert!(rms(&o[50000..90000]) > 0.3);
    }

    #[test]
    fn reverse_flips() {
        let mut s = write("rev", 9600, |t| t);
        s.reverse = true;
        let o = all(&s);
        assert!((o[0][0] - 9599.0 / 48000.0).abs() < 1e-5 && o[9599][0] == 0.0);
    }

    #[test]
    fn speed_and_pitch() {
        for (speed, keep, pitch, want_f) in
            [(2.0, true, 0.0, 440.0), (0.5, true, 0.0, 440.0), (2.0, false, 0.0, 880.0), (1.0, true, 12.0, 880.0), (1.0, true, -12.0, 220.0), (1.3, true, 5.0, 587.3)]
        {
            let mut s = write(&format!("sp{speed}{keep}{pitch}"), 144000, sine(440.0));
            (s.speed, s.keep_pitch, s.pitch) = (speed, keep, pitch);
            let o = all(&s);
            assert_eq!(o.len(), (144000.0 / speed).round() as usize);
            let f = freq(&o);
            assert!((f - want_f).abs() < want_f * 0.012, "speed {speed} pitch {pitch}: {f} != {want_f}");
            let r = rms(&o[4000..o.len() - 4000]);
            assert!((r - 0.3535).abs() < 0.03, "음량 {r}");
        }
    }

    #[test]
    fn seek_matches_full_render() {
        let mut s = write("seek", 144000, sine(330.0));
        s.speed = 1.5;
        s.keep_pitch = false;
        let a = all(&s);
        let sp = Spec::Clip { clip: s };
        let b = collect(&mut *open(&sp, 30000, 1.0, false).unwrap());
        assert_eq!(b.len(), a.len() - 30000);
        for i in (500..60000).step_by(97) {
            assert!((a[30000 + i][0] - b[i][0]).abs() < 1e-3);
        }
    }

    #[test]
    fn fades_and_gain() {
        let mut s = write("fade", 96000, |_| 0.25);
        (s.fade_in, s.fade_out, s.gain) = (0.5, 0.5, 6.0206);
        let o = all(&s);
        assert!(o[0][0].abs() < 1e-3 && o[95999][0].abs() < 1e-3);
        assert!((o[48000][0] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn normalize() {
        let mut s = write("norm", 144000, sine(997.0));
        (s.norm, s.norm_target) = ("peak".into(), -1.0);
        let pk = all(&s).iter().fold(0f32, |m, f| m.max(f[0].abs())) as f64;
        assert!((20.0 * pk.log10() + 1.0).abs() < 0.05, "peak {pk}");
        // 스테레오 0dBFS 997Hz 사인 = 0 LUFS (모노 한 채널이면 -3.01)
        let (p, l) = measure(&s).unwrap();
        assert!((p + 6.02).abs() < 0.05 && (l + 6.02).abs() < 0.15, "{p} {l}");
        (s.norm, s.norm_target) = ("lufs".into(), -16.0);
        let mut m = Loudness::new(R);
        m.add(&all(&s));
        assert!((m.lufs() + 16.0).abs() < 0.2, "{}", m.lufs());
    }

    #[test]
    fn limiter_holds_ceiling() {
        let mut s = write("lim", 96000, |t| sine(90.0)(t) + if (t * 7.0).fract() < 0.01 { 0.9 } else { 0.0 });
        s.gain = 14.0;
        assert!(all(&s).iter().all(|f| f[0].abs() <= 1.0));
    }

    #[test]
    fn loop_is_seamless() {
        let mut s = write("loop", 96000, |t| sine(123.4)(t) * (1.0 + t * 0.4));
        s.loop_ms = 100.0;
        s.fx = vec![fx("echo", &[("mix", 40.0)])];
        let o = all(&s);
        assert_eq!(o.len(), 96000 - 4800);
        let j = (o[0][0] - o[o.len() - 1][0]).abs();
        assert!(j < 0.05, "루프 이음매 {j}");
        // 끝없이 재생하면 한 바퀴 뒤 같은 소리
        let sp = Spec::Clip { clip: s };
        let mut r = open(&sp, 0, 1.0, true).unwrap();
        let mut b = vec![[0f32; 2]; o.len() * 2];
        assert_eq!(r.pull(&mut b).unwrap(), b.len());
        for i in (0..o.len()).step_by(501) {
            assert!((b[i][0] - b[i + o.len()][0]).abs() < 0.01);
        }
    }

    #[test]
    fn denoise_reduces_noise_keeps_signal() {
        let seed = std::cell::Cell::new(1u32);
        let noise = || {
            let mut x = seed.get();
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            seed.set(x);
            (x as f64 / u32::MAX as f64 - 0.5) * 0.04
        };
        // 0~1초 잡음만, 그 뒤 소리 + 잡음
        let mut s = write("nr", 192000, |t| noise() + if t > 1.0 { sine(500.0)(t) } else { 0.0 });
        let before = all(&s);
        s.fx = vec![fx("denoise", &[("amt", 24.0), ("sens", 60.0)])];
        let o = all(&s);
        assert_eq!(o.len(), before.len());
        let cut = 20.0 * (rms(&o[5000..40000]) / rms(&before[5000..40000])).log10();
        assert!(cut < -12.0, "잡음 감소 {cut} dB");
        assert!((rms(&o[80000..180000]) - 0.3535).abs() < 0.02);
        // 지연 보정: 위상이 그대로인지
        let d: f64 = (100000..110000).map(|i| ((o[i][0] - before[i][0]) as f64).powi(2)).sum::<f64>() / 10000.0;
        assert!(d.sqrt() < 0.03, "위상 {}", d.sqrt());
    }

    #[test]
    fn every_effect_is_stable() {
        for t in [
            "eq", "filter", "comp", "gate", "deess", "punch", "bass", "denoise", "reverb", "echo", "chorus", "flanger", "vibrato",
            "phaser", "stereo", "tremolo", "autopan", "ring", "dist", "crush", "invert", "dc", "limit", "classic", "notch", "geq",
            "shelf", "curve", "band", "wah", "vocoder", "delay", "declick", "declip",
        ] {
            for sr in [8000u32, 44100, 96000] {
                let mut s = write(&format!("fx{t}{sr}"), sr as usize, |x| sine(220.0)(x) + sine(2500.0)(x) * 0.3);
                s.rate = sr;
                s.ranges = vec![Range { a: 0.0, b: 1.0, g: 1.0 }];
                s.fx = vec![fx(t, &[])];
                let o = all(&s);
                assert!(o.iter().all(|f| f[0].is_finite() && f[1].is_finite()), "{t} {sr}");
                let r = rms(&o[..sr as usize]);
                assert!(r > 0.02 && r < 0.9, "{t} {sr}: rms {r}");
            }
        }
    }

    fn tone(f: f64, a: f64) -> impl Fn(f64) -> f64 {
        move |t| a * (2.0 * std::f64::consts::PI * f * t).sin()
    }
    /// 그 주파수 성분의 크기
    fn amp(x: &[Fr], ch: usize, f: f64) -> f64 {
        let v = &x[x.len() / 4..x.len() * 3 / 4];
        let (mut c, mut s, mut n) = (0.0, 0.0, 0.0);
        for (i, y) in v.iter().enumerate() {
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / v.len() as f64).cos();
            let (b, a) = (2.0 * std::f64::consts::PI * f * i as f64 / R).sin_cos();
            c += y[ch] as f64 * a * w;
            s += y[ch] as f64 * b * w;
            n += w;
        }
        2.0 * (c * c + s * s).sqrt() / n
    }
    /// 효과를 거친 뒤 그 주파수가 몇 dB 달라지는지
    fn change(name: &str, f: f64, e: FxSpec) -> f64 {
        let mut s = write(name, 96000, tone(f, 0.2));
        s.fx = vec![e];
        20.0 * (amp(&all(&s), 0, f) / 0.2).log10()
    }
    /// 왼쪽과 오른쪽이 다른 소리
    fn write2(name: &str, n: usize, l: impl Fn(f64) -> f64, r: impl Fn(f64) -> f64) -> ClipSpec {
        let s = write(name, n, |_| 0.0);
        let mut v = Vec::with_capacity(n * 8);
        for i in 0..n {
            v.extend((l(i as f64 / R) as f32).to_le_bytes());
            v.extend((r(i as f64 / R) as f32).to_le_bytes());
        }
        std::fs::write(&s.pcm, v).unwrap();
        s
    }

    #[test]
    fn invert_and_dc() {
        let mut s = write("inv", 48000, sine(440.0));
        let a = all(&s);
        s.fx = vec![fx("invert", &[])];
        assert!(all(&s).iter().zip(&a).all(|(x, y)| x[0] == -y[0] && x[1] == -y[1]));
        s.fx = vec![fx("invert", &[("ch", 1.0)])];
        assert!(all(&s).iter().zip(&a).all(|(x, y)| x[0] == -y[0] && x[1] == y[1]));
        let mut s = write("dc", 96000, |t| sine(200.0)(t) * 0.5 + 0.2);
        s.fx = vec![fx("dc", &[])];
        let o = all(&s);
        assert!((o.iter().map(|f| f[0] as f64).sum::<f64>() / 96000.0).abs() < 1e-4);
        assert!(o[0][0].abs() < 1e-3);
    }

    #[test]
    fn filters_cut_where_they_should() {
        // 필터의 기울기: 차단 주파수의 한 옥타브 바깥
        for (i, want) in [-7.0, -12.3, -24.1, -36.1, -48.2].into_iter().enumerate() {
            let d = change("slope", 1000.0, fx("filter", &[("lo", 2000.0), ("slope", i as f64)]));
            assert!((d - want).abs() < 0.6, "기울기 {i}: {d}");
        }
        let c = |f: f64, p: &[(&str, f64)]| {
            let mut v = vec![("freq", 1000.0), ("ripple", 1.0), ("att", 40.0)];
            v.extend(p);
            change("cl", f, fx("classic", &v))
        };
        for (ty, n) in [(0.0, 1.0), (0.0, 4.0), (0.0, 7.0), (1.0, 4.0), (1.0, 5.0), (2.0, 4.0), (2.0, 5.0)] {
            for high in [0.0, 1.0] {
                let p = [("type", ty), ("order", n), ("pass", high)];
                let (pass, stop) = if high > 0.0 { (8000.0, 125.0) } else { (125.0, 8000.0) };
                let (a, b) = (c(pass, &p), c(stop, &p));
                assert!(a > -1.1 && a < 0.1, "{ty} {n} {high} 통과 {a}");
                assert!(b < if n == 1.0 { -17.0 } else { -39.5 }, "{ty} {n} {high} 차단 {b}");
                let at = c(1000.0, &p);
                let want = [-3.01, -1.0, -40.0][ty as usize];
                assert!((at - want).abs() < 0.3, "{ty} {n} {high} 경계 {at}");
            }
        }
        assert!(change("no", 60.0, fx("notch", &[("freq", 60.0), ("q", 5.0)])) < -40.0);
        assert!(change("no", 180.0, fx("notch", &[("freq", 60.0), ("q", 5.0), ("n", 3.0)])) < -40.0);
        assert!(change("no", 300.0, fx("notch", &[("freq", 60.0), ("n", 3.0)])).abs() < 0.3);
        assert!((change("ge", 1000.0, fx("geq", &[("g6", 9.0)])) - 9.0).abs() < 0.2);
        assert!((change("sh", 60.0, fx("shelf", &[("lo", 12.0), ("lof", 500.0)])) - 12.0).abs() < 0.5);
        assert!((change("sh", 12000.0, fx("shelf", &[("hi", -9.0), ("hif", 2000.0)])) + 9.0).abs() < 0.5);
    }

    #[test]
    fn curve_and_band_follow_the_drawing() {
        let p = [("n", 3.0), ("f1", 200.0), ("g1", 0.0), ("f2", 1000.0), ("g2", 12.0), ("f3", 5000.0), ("g3", -18.0)];
        for (f, want) in [(100.0, 0.0), (200.0, 0.0), (1000.0, 12.0), (5000.0, -18.0), (12000.0, -18.0)] {
            let d = change("cv", f, fx("curve", &p));
            assert!((d - want).abs() < 0.4, "{f} Hz: {d}");
        }
        let b = [("lo", 1000.0), ("hi", 2000.0), ("gain", -80.0)];
        assert!(change("bd", 1500.0, fx("band", &b)) < -60.0);
        assert!(change("bd", 900.0, fx("band", &b)).abs() < 0.1 && change("bd", 2200.0, fx("band", &b)).abs() < 0.1);
        // 지연 보정: 아무것도 바꾸지 않는 곡선이면 원래 소리와 같은 자리
        let mut s = write("cv0", 48000, sine(300.0));
        let a = all(&s);
        s.fx = vec![fx("curve", &[("n", 1.0), ("f1", 500.0), ("g1", 0.0)])];
        assert!(all(&s).iter().zip(&a).skip(200).all(|(x, y)| (x[0] - y[0]).abs() < 1e-3));
    }

    #[test]
    fn limiter_effect_keeps_threshold() {
        for kind in 0..4 {
            let mut s = write("limfx", 96000, |t| sine(90.0)(t) + if (t * 7.0).fract() < 0.01 { 0.4 } else { 0.0 });
            s.fx = vec![fx("limit", &[("kind", kind as f64), ("gain", 12.0), ("thr", -6.0)])];
            let pk = all(&s).iter().fold(0f32, |m, f| m.max(f[0].abs()));
            assert!(pk <= 0.5013 && pk > 0.4, "방식 {kind}: {pk}");
            s.fx = vec![fx("limit", &[("kind", kind as f64), ("gain", -20.0), ("thr", -1.0)])];
            let a = all(&s);
            let d = write("limfx", 96000, |t| sine(90.0)(t) + if (t * 7.0).fract() < 0.01 { 0.4 } else { 0.0 });
            assert!(all(&d).iter().zip(&a).all(|(x, y)| (x[0] * 0.1 - y[0]).abs() < 1e-3), "작은 소리는 그대로 {kind}");
        }
    }

    #[test]
    fn every_distortion_and_tremolo_shape() {
        for k in 0..12 {
            let mut s = write("dt", 48000, |t| sine(220.0)(t) * 0.8);
            s.fx = vec![fx("dist", &[("type", k as f64)])];
            let o = all(&s);
            let r = rms(&o[4000..]);
            let mean = o[4000..].iter().map(|f| f[0] as f64).sum::<f64>() / 44000.0;
            assert!(r > 0.05 && r < 0.9 && mean.abs() < 0.01, "디스토션 {k}: {r} {mean}");
            if k == 7 {
                assert!(amp(&o, 0, 440.0) > 0.02, "짝수 배음");
            }
        }
        for k in 0..5 {
            let mut s = write("tr", 48000, |_| 0.5);
            s.fx = vec![fx("tremolo", &[("wave", k as f64), ("rate", 4.0), ("depth", 100.0)])];
            let o = all(&s);
            let (lo, hi) = o[12000..].iter().fold((1f32, 0f32), |m, f| (m.0.min(f[0]), m.1.max(f[0])));
            assert!(lo < 0.01 && hi > 0.49, "트레몰로 {k}: {lo} {hi}");
            assert!((o[36000..].iter().map(|f| f[0] as f64).sum::<f64>() / 12000.0 - 0.25).abs() < 0.01);
        }
    }

    #[test]
    fn delay_repeats_exactly_n_times() {
        let hit = |t: f64| if t < 0.01 { 0.8 } else { 0.0 };
        let mut s = write("dl", 4800, hit);
        s.fx = vec![fx("delay", &[("time", 200.0), ("n", 3.0), ("lvl", -6.0206), ("mix", 50.0)])];
        let o = all(&s);
        for (k, want) in [0.8, 0.4, 0.2, 0.1, 0.0].into_iter().enumerate() {
            let v = o.get(k * 9600 + 200).map_or(0.0, |f| f[0]);
            assert!((v - want).abs() < 1e-3, "{k}: {v}");
        }
        // 공 튀기기: 간격이 점점 짧아짐
        let t = extra::delay_times(&fx("delay", &[("mode", 1.0), ("time", 400.0), ("n", 4.0)]));
        assert!((t[0] - 0.4).abs() < 1e-9 && (t[1] - 0.7).abs() < 1e-9 && (t[3] - 1.0).abs() < 1e-9);
        // 반복마다 음높이 올리기
        let mut s = write("dl2", 24000, sine(440.0));
        s.fx = vec![fx("delay", &[("time", 1000.0), ("n", 1.0), ("semi", 12.0), ("lvl", 0.0), ("mix", 100.0)])];
        let o = all(&s);
        assert!(amp(&o[50000..70000], 0, 880.0) > 0.3 && amp(&o[50000..70000], 0, 440.0) < 0.05);
    }

    #[test]
    fn vocal_splits_center_and_sides() {
        // 가운데 440Hz, 왼쪽에만 1000Hz, 오른쪽에만 1700Hz
        let mut s = write2("vo", 96000, |t| tone(440.0, 0.3)(t) + tone(1000.0, 0.2)(t), |t| tone(440.0, 0.3)(t) + tone(1700.0, 0.2)(t));
        s.fx = vec![fx("vocal", &[("act", 0.0)])];
        let o = all(&s);
        assert!(amp(&o, 0, 440.0) < 0.01 && (amp(&o, 0, 1000.0) - 0.2).abs() < 0.02 && amp(&o, 0, 1700.0) < 0.01);
        s.fx = vec![fx("vocal", &[("act", 1.0)])];
        let o = all(&s);
        assert!((amp(&o, 1, 440.0) - 0.3).abs() < 0.02 && amp(&o, 1, 1000.0) < 0.01 && amp(&o, 1, 1700.0) < 0.01);
    }

    #[test]
    fn vocoder_follows_the_voice() {
        let mut s = write("vc", 96000, |t| if t < 1.0 { sine(600.0)(t) + sine(1300.0)(t) * 0.5 } else { 0.0 });
        s.fx = vec![fx("vocoder", &[("freq", 100.0)])];
        let o = all(&s);
        let (a, b) = (rms(&o[10000..46000]), rms(&o[70000..]));
        assert!((a - 0.395).abs() < 0.1 && b < 1e-3, "{a} {b}");
        assert!(amp(&o[..48000], 0, 600.0) > 5.0 * amp(&o[..48000], 0, 5000.0));
    }

    #[test]
    fn mends_clicks_and_clipping() {
        let music = |t: f64| tone(220.0, 0.25)(t) + tone(523.0, 0.15)(t) + tone(1800.0, 0.05)(t);
        let err = |o: &[Fr]| (o[2000..90000].iter().enumerate().map(|(i, f)| (f[0] as f64 - music((i + 2000) as f64 / R)).powi(2)).sum::<f64>() / 88000.0).sqrt();
        let clicks = |t: f64| {
            let i = (t * R).round() as i64;
            music(t) + if i % 7919 < 12 { 0.5 * if i % 2 == 0 { 1.0 } else { -0.7 } } else { 0.0 }
        };
        let mut s = write("ck", 96000, clicks);
        let before = err(&all(&s));
        s.fx = vec![fx("declick", &[])];
        let after = err(&all(&s));
        assert!(after < before / 20.0, "클릭 {before} → {after}");
        // 멀쩡한 소리는 건드리지 않음
        let mut s = write("ck2", 96000, music);
        s.fx = vec![fx("declick", &[])];
        assert!(err(&all(&s)) < 1e-6);
        // 최대 크기에서 잘린 소리
        let mut s = write("cp", 96000, |t| music(t).clamp(-0.3, 0.3));
        let before = err(&all(&s));
        s.fx = vec![fx("declip", &[("gain", 0.0)])];
        let after = err(&all(&s));
        assert!(after < before / 8.0, "클리핑 {before} → {after}");
        // 고른 자리만 고치기
        let mut s = write("fx", 96000, |t| if (t * R) as i64 / 40 == 1000 { 0.9 } else { music(t) });
        let before = err(&all(&s));
        s.fix = vec![(39995.0 / R, 40045.0 / R)];
        let after = err(&all(&s));
        assert!(after < before / 50.0, "고치기 {before} → {after}");
    }

    #[test]
    fn smear_stretches_far() {
        let mut s = write2("sm", 48000, sine(440.0), |t| sine(440.0)(t) * 0.5);
        (s.speed, s.smear) = (0.05, true);
        let o = all(&s);
        assert_eq!(o.len(), 960000);
        let m = &o[100000..860000];
        assert!((rms(m) - 0.3535).abs() < 0.06, "음량 {}", rms(m));
        assert!((freq(&o) - 440.0).abs() < 8.0, "{}", freq(&o));
        let r = (m.iter().map(|f| (f[1] as f64).powi(2)).sum::<f64>() / m.len() as f64).sqrt();
        assert!((r / rms(m) - 0.5).abs() < 0.01, "좌우 {r}");
        // 중간부터 재생해도 같은 소리
        let sp = Spec::Clip { clip: s };
        let b = collect(&mut *open(&sp, 500000, 1.0, false).unwrap());
        assert!((0..100000).step_by(997).all(|i| (b[i + 2000][0] - o[502000 + i][0]).abs() < 1e-3));
    }

    #[test]
    fn slide_changes_speed_and_pitch_along_the_way() {
        let s = write("sl", 192000, sine(440.0));
        // 음높이만 한 옥타브 올라감: 길이는 그대로
        let o = slide(&s, (1.0, 1.0), (0.0, 12.0)).unwrap();
        assert!((o.len() as f64 - 192000.0).abs() < 2000.0, "길이 {}", o.len());
        let f = |a: f64| {
            let i = (o.len() as f64 * a) as usize;
            let v = &o[i - 2400..i + 2400];
            v.windows(2).filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0).count() as f64 * 10.0
        };
        for (a, want) in [(0.05, 453.0), (0.5, 622.0), (0.95, 850.0)] {
            assert!((f(a) - want).abs() < 16.0, "{a}: {} != {want}", f(a));
        }
        // 속도만 1 → 2배: 음높이는 그대로, 길이는 4초 / 평균
        let o = slide(&s, (1.0, 2.0), (0.0, 0.0)).unwrap();
        let want = 192000.0 * (0.5 / 2f64.ln());
        assert!((o.len() as f64 - want).abs() < 2500.0, "{} != {want}", o.len());
        assert!((freq(&o) - 440.0).abs() < 6.0);
        assert!((rms(&o[5000..o.len() - 5000]) - 0.3535).abs() < 0.03);
    }

    #[test]
    fn fade_shapes() {
        for (c, mid) in [("sine", 0.7071), ("linear", 0.5), ("exp", 0.125), ("log", 0.875), ("s", 0.5), ("studio", 0.5)] {
            let mut s = write("fs", 96000, |_| 0.5);
            (s.fade_in, s.fade_out, s.curve) = (0.5, 0.5, c.into());
            let o = all(&s);
            assert!((o[12000][0] - 0.5 * mid as f32).abs() < 1e-3, "{c} {}", o[12000][0]);
            assert!((o[84000][0] - 0.5 * mid as f32).abs() < 2e-3, "{c} {}", o[84000][0]);
            s.low = 0.4;
            let o = all(&s);
            assert!((o[0][0] - 0.2).abs() < 1e-3 && (o[48000][0] - 0.5).abs() < 1e-4);
        }
        // 스튜디오 페이드는 고음이 먼저 빠짐
        let mut s = write("fs2", 96000, tone(9000.0, 0.5));
        (s.fade_out, s.curve) = (1.5, "studio".into());
        assert!(rms(&all(&s)[72000..80000]) < 0.05);
    }

    #[test]
    fn ducking_follows_the_line() {
        let a = write("du", 192000, |_| 0.5);
        let mut m = mix(vec![(&a, 1.0)]);
        m.items[0].duck = vec![(1.0, 0.0), (1.5, -20.0), (2.0, -20.0), (3.0, 0.0)];
        let mut r = open(&Spec::Mix(m.clone()), 0, 1.0, false).unwrap();
        let o = collect(&mut *r);
        for (t, want) in [(1.5, 0.5), (2.25, 0.5 * db(-10.0)), (2.8, 0.05), (4.5, 0.5)] {
            let v = o[(t * R) as usize][0] as f64;
            assert!((v - want).abs() < 0.002, "{t}: {v} != {want}");
        }
        // 재생 중에 바뀌어도 튀지 않음
        let mut r = open(&Spec::Mix(m.clone()), 0, 1.0, false).unwrap();
        let mut b = vec![[0f32; 2]; 130000];
        r.pull(&mut b).unwrap();
        m.items[0].duck.clear();
        assert!(r.update(&Spec::Mix(m), 1.0));
        r.pull(&mut b[..20000]).unwrap();
        assert!(b[0][0] < 0.06 && b[10000][0] > 0.49 && step(&b[..20000]) < 0.003);
    }

    #[test]
    fn late_effects_restart_only_when_added() {
        let mut s = write("lt", 96000, sine(200.0));
        s.fx = vec![fx("curve", &[("n", 1.0), ("f1", 500.0), ("g1", 0.0)])];
        let mut r = open(&Spec::Clip { clip: s.clone() }, 0, 1.0, false).unwrap();
        s.fx[0].p.insert("g1".into(), -3.0);
        assert!(r.update(&Spec::Clip { clip: s.clone() }, 1.0));
        s.fx.push(fx("limit", &[]));
        assert!(!r.update(&Spec::Clip { clip: s }, 1.0));
    }

    /// 효과마다 1초를 처리하는 데 걸리는 시간 (cargo test --release speed -- --ignored --nocapture)
    #[test]
    #[ignore]
    fn speed_of_effects() {
        for t in ["reverb", "denoise", "classic", "geq", "curve", "band", "vocal", "vocoder", "delay", "declick", "declip", "limit", "wah", "dist"] {
            let mut s = write("spd", 480000, |x| sine(220.0)(x) + sine(2500.0)(x) * 0.3);
            s.fx = vec![fx(t, if t == "delay" { &[("semi", 1.0), ("n", 20.0), ("time", 500.0)] } else { &[] })];
            let a = std::time::Instant::now();
            all(&s);
            println!("{t}: {:.0}배속", 10.0 / a.elapsed().as_secs_f64());
        }
    }

    #[test]
    fn reverb_decays_on_time() {
        let mut s = write("rv", 4800, |t| if t < 0.05 { sine(700.0)(t) } else { 0.0 });
        s.fx = vec![fx("reverb", &[("decay", 1.5), ("mix", 100.0), ("damp", 0.0)])];
        let o = all(&s);
        let early = rms(&o[7200..12000]);
        let late = rms(&o[o.len() - 4800..]);
        let d = 20.0 * (late / early).log10();
        assert!(d < -40.0 && d > -75.0, "감쇠 {d} dB");
    }

    #[test]
    fn mix_concat_and_overlay() {
        let a = write("m1", 48000, |_| 0.3);
        let b = write("m2", 48000, |_| 0.2);
        let it = |c: &ClipSpec, start, x_in, x_out| MixItem { clip: c.clone(), start, x_in, x_out, duck: vec![] };
        let mk = |items| Spec::Mix(MixSpec { rate: 48000, items, norm: "off".into(), ..Default::default() });
        let o = collect(&mut *open(&mk(vec![it(&a, 0.0, 0.0, 0.0), it(&b, 1.5, 0.0, 0.0)]), 0, 1.0, false).unwrap());
        assert_eq!(o.len(), 120000);
        assert!((o[1000][0] - 0.3).abs() < 1e-4 && o[60000][0].abs() < 1e-6 && (o[100000][0] - 0.2).abs() < 1e-4);
        let o = collect(&mut *open(&mk(vec![it(&a, 0.0, 0.0, 0.0), it(&b, 0.25, 0.0, 0.0)]), 0, 1.0, false).unwrap());
        assert_eq!(o.len(), 60000);
        assert!((o[30000][0] - 0.5).abs() < 1e-4);
        // 크로스페이드
        let o = collect(&mut *open(&mk(vec![it(&a, 0.0, 0.0, 0.5), it(&b, 0.5, 0.5, 0.0)]), 0, 1.0, false).unwrap());
        assert_eq!(o.len(), 72000);
        assert!((o[24000][0] - 0.3).abs() < 1e-3 && (o[48000][0] - 0.2).abs() < 1e-3);
    }

    #[test]
    fn live_update_keeps_playing() {
        let mut s = write("live", 96000, sine(200.0));
        s.fx = vec![fx("eq", &[("b1", 3.0)])];
        let mut r = open(&Spec::Clip { clip: s.clone() }, 0, 1.0, false).unwrap();
        let mut b = vec![[0f32; 2]; 4800];
        r.pull(&mut b).unwrap();
        let last = b[4799][0];
        s.fx[0].p.insert("b1".into(), -12.0);
        s.fx.push(fx("reverb", &[]));
        assert!(r.update(&Spec::Clip { clip: s.clone() }, 1.0));
        r.pull(&mut b).unwrap();
        assert!((b[0][0] - last).abs() < 0.05);
        s.speed = 2.0;
        assert!(!r.update(&Spec::Clip { clip: s }, 1.0));
    }

    fn mix(items: Vec<(&ClipSpec, f64)>) -> MixSpec {
        let items = items.into_iter().map(|(c, start)| MixItem { clip: c.clone(), start, x_in: 0.0, x_out: 0.0, duck: vec![] }).collect();
        MixSpec { rate: 48000, items, norm: "off".into(), ..Default::default() }
    }
    fn step(o: &[Fr]) -> f32 {
        o.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn mix_window_plays_only_that_part() {
        let a = write("w", 96000, sine(300.0));
        let full = collect(&mut *open(&Spec::Mix(mix(vec![(&a, 0.0)])), 0, 1.0, false).unwrap());
        assert_eq!(full.len(), 96000);
        assert!((0..96000).step_by(77).all(|i| (full[i][0] - sine(300.0)(i as f64 / R) as f32).abs() < 1e-6));
        let m = MixSpec { from: 0.5, to: Some(1.25), ..mix(vec![(&a, 0.0)]) };
        let mut r = open(&Spec::Mix(m), 1000, 1.0, false).unwrap();
        assert_eq!((r.total(), r.pos()), (36000, 1000));
        let o = collect(&mut *r);
        assert_eq!(o.len(), 35000);
        assert!((200..34000).step_by(77).all(|i| (o[i][0] - full[25000 + i][0]).abs() < 1e-6));
        assert!(o[34999][0].abs() < 0.02);
    }

    #[test]
    fn mix_live_edit_has_no_click() {
        // 재생 중에 음량 · 배치 · 잘라 낸 곳이 바뀌어도 끊기거나 튀지 않고 같은 위치에서 이어짐
        let a = write("la", 192000, sine(120.0));
        let b = write("lb", 192000, sine(90.0));
        let mut m = mix(vec![(&a, 0.0), (&b, 0.5)]);
        let mut r = open(&Spec::Mix(m.clone()), 0, 1.0, false).unwrap();
        let mut out = vec![];
        let mut buf = vec![[0f32; 2]; 2000];
        for k in 0..60 {
            match k {
                20 => m.items[0].clip.gain = -6.0,
                26 => m.items[0].clip.gain = 3.0, // 리미터가 새로 필요해짐 → 클립 다시 시작
                32 => m.items[1].start = 0.8,
                38 => m.items[1].clip.ranges = vec![Range { a: 0.0, b: 1.0, g: 1.0 }, Range { a: 2.0, b: 4.0, g: 1.0 }],
                44 => m.items[1].clip.speed = 1.5,
                50 => drop(m.items.remove(1)),
                _ => {}
            }
            if k >= 20 && k % 6 == 2 {
                assert!(r.update(&Spec::Mix(m.clone()), 1.0));
                assert_eq!(r.pos(), k as i64 * 2000);
            }
            assert_eq!(r.pull(&mut buf).unwrap(), 2000);
            out.extend_from_slice(&buf);
        }
        assert!(step(&out) < 0.035, "튐 {}", step(&out));
        assert!(rms(&out[110000..]) > 0.4);
        // 지금 위치보다 앞에서 끝나게 바뀌면 이어서 재생할 수 없음
        m.to = Some(1.0);
        assert!(!r.update(&Spec::Mix(m), 1.0));
    }

    #[test]
    fn mix_loop_is_seamless() {
        let a = write("ml", 96000, |t| sine(123.4)(t) * (1.0 - t * 0.2));
        let m = MixSpec { loop_ms: 80.0, ..mix(vec![(&a, 0.0), (&a, 1.0)]) };
        let mut r = open(&Spec::Mix(m), 0, 1.0, true).unwrap();
        let n = r.total() as usize;
        assert_eq!(n, 144000 - 3840);
        let mut b = vec![[0f32; 2]; n * 2 + 500];
        assert_eq!(r.pull(&mut b).unwrap(), b.len());
        assert_eq!(r.pos(), 500);
        assert!(step(&b[n - 200..n + 200]) < 0.03, "이음매 {}", step(&b[n - 200..n + 200]));
        assert!((0..n).step_by(501).all(|i| (b[i][0] - b[i + n][0]).abs() < 1e-3));
    }
}
