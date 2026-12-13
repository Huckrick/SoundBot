// SPDX-License-Identifier: GPL-3.0-or-later

//! Stereo Schroeder/Freeverb network with the legacy reverb's control scaling.

const COMBS: [u32; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALL_PASSES: [u32; 4] = [556, 441, 341, 225];

struct Delay {
    samples: Vec<f32>,
    index: usize,
}

impl Delay {
    fn new(tuning: u32, rate: u32, channel: usize) -> Self {
        let spread = if channel == 0 { 0 } else { 23 };
        let length = ((tuning + spread) * rate / 44_100).max(1) as usize;
        Self {
            samples: vec![0.0; length],
            index: 0,
        }
    }

    fn current(&self) -> f32 {
        self.samples[self.index]
    }

    fn push(&mut self, sample: f32) {
        self.samples[self.index] = if sample.abs() < f32::MIN_POSITIVE {
            0.0
        } else {
            sample
        };
        self.index += 1;
        if self.index == self.samples.len() {
            self.index = 0;
        }
    }
}

struct Network {
    combs: [Delay; 8],
    history: [f32; 8],
    filters: [Delay; 4],
}

impl Network {
    fn new(rate: u32, channel: usize) -> Self {
        Self {
            combs: COMBS.map(|size| Delay::new(size, rate, channel)),
            history: [0.0; 8],
            filters: ALL_PASSES.map(|size| Delay::new(size, rate, channel)),
        }
    }

    fn step(&mut self, input: f32, damping: f32, feedback: f32) -> f32 {
        let mut sum = 0.0;
        for (delay, history) in self.combs.iter_mut().zip(&mut self.history) {
            let previous = delay.current();
            *history = previous + damping * (*history - previous);
            delay.push(input + *history * feedback);
            sum += previous;
        }
        for delay in &mut self.filters {
            let previous = delay.current();
            delay.push(sum + previous * 0.5);
            sum = previous - sum;
        }
        sum
    }
}

pub struct Reverb {
    left: Network,
    right: Network,
    channels: usize,
    damping: f32,
    feedback: f32,
    near: f32,
    far: f32,
    wet: f32,
}

impl Reverb {
    pub fn new(rate: u32, channels: usize, wet: f32, size: f32, damping: f32, width: f32) -> Self {
        Self {
            left: Network::new(rate, 0),
            right: Network::new(rate, 1),
            channels,
            damping: damping * 0.4,
            feedback: size * 0.28 + 0.7,
            near: 1.5 * (1.0 + width),
            far: 1.5 * (1.0 - width),
            wet,
        }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        let dry = 1.0 - self.wet;
        for frame in samples.chunks_exact_mut(self.channels) {
            let input = frame.iter().sum::<f32>() * 0.015;
            let left = self.left.step(input, self.damping, self.feedback);
            if self.channels == 2 {
                let right = self.right.step(input, self.damping, self.feedback);
                frame[0] = frame[0] * dry + (left * self.near + right * self.far) * self.wet;
                frame[1] = frame[1] * dry + (right * self.near + left * self.far) * self.wet;
            } else {
                frame[0] = frame[0] * dry + left * self.near * self.wet;
            }
        }
    }
}
