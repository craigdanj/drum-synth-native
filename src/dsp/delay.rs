//! Tempo-synced stereo delay with ping-pong and a tone filter in the feedback path.

use super::voice::Svf;

pub struct Delay {
    sr: f32,
    l: Vec<f32>,
    r: Vec<f32>,
    w: usize,
    /// Smoothed delay time in samples.
    time: f32,
    tone_l: Svf,
    tone_r: Svf,
    tone_hz: f32,
}

impl Delay {
    pub fn new() -> Self {
        Self {
            sr: 48_000.0,
            l: vec![],
            r: vec![],
            w: 0,
            time: 0.0,
            tone_l: Svf::default(),
            tone_r: Svf::default(),
            tone_hz: 0.0,
        }
    }

    /// Allocates (call from `prepare`). Holds up to 4 s.
    pub fn prepare(&mut self, sr: f32) {
        self.sr = sr;
        let n = (sr * 4.0) as usize + 4;
        self.l = vec![0.0; n];
        self.r = vec![0.0; n];
        self.w = 0;
        self.time = 0.0;
        self.tone_hz = 0.0;
    }

    pub fn reset(&mut self) {
        self.l.fill(0.0);
        self.r.fill(0.0);
        self.tone_l = Svf::default();
        self.tone_r = Svf::default();
    }

    pub fn set_tone(&mut self, hz: f32) {
        if (hz - self.tone_hz).abs() > 1.0 {
            self.tone_hz = hz;
            self.tone_l.set(hz, 0.6, self.sr);
            self.tone_r.set(hz, 0.6, self.sr);
        }
    }

    #[inline]
    fn read(buf: &[f32], w: usize, d: f32) -> f32 {
        let n = buf.len();
        let pos = w as f32 + n as f32 - d;
        let i = pos as usize;
        let f = pos - i as f32;
        let a = buf[i % n];
        let b = buf[(i + 1) % n];
        a + (b - a) * f
    }

    /// One stereo sample in (the send), wet out. `target` delay in samples.
    #[inline]
    pub fn tick(&mut self, inl: f32, inr: f32, target: f32, fb: f32, pingpong: f32) -> (f32, f32) {
        if self.l.is_empty() {
            return (0.0, 0.0);
        }
        let max = (self.l.len() - 3) as f32;
        // glide to a new time over ~50 ms rather than jumping (no clicks)
        let target = target.clamp(2.0, max);
        if self.time < 2.0 {
            self.time = target;
        }
        self.time += (target - self.time) * 0.0005;
        let dl = Self::read(&self.l, self.w, self.time);
        let dr = Self::read(&self.r, self.w, self.time);
        let dl = self.tone_l.tick(dl).0;
        let dr = self.tone_r.tick(dr).0;
        // ping-pong: feed each side's echo into the other side
        let mono = (inl + inr) * 0.5;
        let in_l = inl * (1.0 - pingpong) + mono * pingpong;
        let in_r = inr * (1.0 - pingpong);
        let xl = dl * (1.0 - pingpong) + dr * pingpong;
        let xr = dr * (1.0 - pingpong) + dl * pingpong;
        self.l[self.w] = in_l + xl * fb;
        self.r[self.w] = in_r + xr * fb;
        self.w = (self.w + 1) % self.l.len();
        (dl, dr)
    }
}

impl Default for Delay {
    fn default() -> Self {
        Self::new()
    }
}
