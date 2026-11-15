//! A small multilayer perceptron (one ReLU hidden layer, softmax output)
//! trained with deterministic SGD + momentum; inputs are standardised.
//! Weights can be quantised to INT8 (symmetric, one scale per layer).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mlp {
    pub labels: Vec<String>,
    pub mean: Vec<f32>,
    pub std: Vec<f32>,
    pub w1: Vec<f32>, // hidden × inputs
    pub b1: Vec<f32>,
    pub w2: Vec<f32>, // classes × hidden
    pub b2: Vec<f32>,
    pub inputs: usize,
    pub hidden: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub train_acc: f32,
    pub test_acc: f32,
    pub test_acc_int8: f32,
    /// confusion[true][predicted] on the test set
    pub confusion: Vec<Vec<usize>>,
    pub train_n: usize,
    pub test_n: usize,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn softmax(z: &mut [f32]) {
    let m = z.iter().copied().fold(f32::MIN, f32::max);
    let mut s = 0.0;
    for v in z.iter_mut() {
        *v = (*v - m).exp();
        s += *v;
    }
    for v in z.iter_mut() {
        *v /= s;
    }
}

impl Mlp {
    fn norm(&self, x: &[f32]) -> Vec<f32> {
        x.iter().zip(&self.mean).zip(&self.std).map(|((v, m), s)| (v - m) / s).collect()
    }

    fn forward(&self, xn: &[f32], w1: &[f32], w2: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let h: Vec<f32> = (0..self.hidden).map(|j| (self.b1[j] + (0..self.inputs).map(|i| w1[j * self.inputs + i] * xn[i]).sum::<f32>()).max(0.0)).collect();
        let k = self.labels.len();
        let mut o: Vec<f32> = (0..k).map(|c| self.b2[c] + (0..self.hidden).map(|j| w2[c * self.hidden + j] * h[j]).sum::<f32>()).collect();
        softmax(&mut o);
        (h, o)
    }

    pub fn predict(&self, x: &[f32]) -> Vec<f32> {
        self.forward(&self.norm(x), &self.w1, &self.w2).1
    }

    /// Predict with INT8-quantised weights (what the exported C does).
    pub fn predict_int8(&self, x: &[f32]) -> Vec<f32> {
        let (q1, s1) = quantize(&self.w1);
        let (q2, s2) = quantize(&self.w2);
        let w1: Vec<f32> = q1.iter().map(|&q| q as f32 * s1).collect();
        let w2: Vec<f32> = q2.iter().map(|&q| q as f32 * s2).collect();
        self.forward(&self.norm(x), &w1, &w2).1
    }
}

pub fn argmax(v: &[f32]) -> usize {
    v.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|x| x.0).unwrap_or(0)
}

/// Symmetric per-tensor INT8: q = round(w / scale), scale = max|w| / 127.
pub fn quantize(w: &[f32]) -> (Vec<i8>, f32) {
    let m = w.iter().fold(0.0f32, |a, v| a.max(v.abs()));
    let scale = if m > 0.0 { m / 127.0 } else { 1.0 };
    (w.iter().map(|v| (v / scale).round().clamp(-127.0, 127.0) as i8).collect(), scale)
}

/// Train on (features, label index). Every 5th sample of each class is held out for testing.
pub fn train(x: &[Vec<f32>], y: &[usize], labels: &[String], hidden: usize, epochs: usize) -> Result<(Mlp, Report), String> {
    let k = labels.len();
    if k < 2 {
        return Err("need at least two labels".into());
    }
    if x.is_empty() || x.len() != y.len() {
        return Err("no training data".into());
    }
    let d = x[0].len();
    let mut seen = vec![0usize; k];
    let (mut tr, mut te) = (Vec::new(), Vec::new());
    for (i, &c) in y.iter().enumerate() {
        seen[c] += 1;
        if seen[c].is_multiple_of(5) { te.push(i) } else { tr.push(i) }
    }
    if tr.is_empty() {
        return Err("too few samples".into());
    }
    let n = tr.len() as f32;
    let mean: Vec<f32> = (0..d).map(|j| tr.iter().map(|&i| x[i][j]).sum::<f32>() / n).collect();
    let std: Vec<f32> = (0..d).map(|j| ((tr.iter().map(|&i| (x[i][j] - mean[j]).powi(2)).sum::<f32>() / n).sqrt()).max(1e-6)).collect();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let init = |rng: &mut Rng, fan: usize| (rng.next() * 2.0 - 1.0) * (6.0 / fan as f32).sqrt();
    let mut m = Mlp {
        labels: labels.to_vec(),
        mean,
        std,
        w1: (0..hidden * d).map(|_| init(&mut rng, d + hidden)).collect(),
        b1: vec![0.0; hidden],
        w2: (0..k * hidden).map(|_| init(&mut rng, hidden + k)).collect(),
        b2: vec![0.0; k],
        inputs: d,
        hidden,
    };
    let xn: Vec<Vec<f32>> = x.iter().map(|v| m.norm(v)).collect();
    let (mut v1, mut vb1, mut v2, mut vb2) = (vec![0.0; m.w1.len()], vec![0.0; hidden], vec![0.0; m.w2.len()], vec![0.0; k]);
    let (lr, mom, l2) = (0.05f32, 0.9f32, 1e-4f32);
    let mut order = tr.clone();
    for _ in 0..epochs {
        for i in (1..order.len()).rev() {
            let j = (rng.next() * (i + 1) as f32) as usize % (i + 1);
            order.swap(i, j);
        }
        for &i in &order {
            let (h, o) = m.forward(&xn[i], &m.w1, &m.w2);
            // Output gradient (softmax + cross-entropy).
            let go: Vec<f32> = (0..k).map(|c| o[c] - if c == y[i] { 1.0 } else { 0.0 }).collect();
            let mut gh = vec![0.0f32; hidden];
            for c in 0..k {
                for j in 0..hidden {
                    gh[j] += go[c] * m.w2[c * hidden + j];
                    let g = go[c] * h[j] + l2 * m.w2[c * hidden + j];
                    v2[c * hidden + j] = mom * v2[c * hidden + j] - lr * g;
                    m.w2[c * hidden + j] += v2[c * hidden + j];
                }
                vb2[c] = mom * vb2[c] - lr * go[c];
                m.b2[c] += vb2[c];
            }
            for j in 0..hidden {
                if h[j] <= 0.0 {
                    continue;
                }
                for a in 0..d {
                    let g = gh[j] * xn[i][a] + l2 * m.w1[j * d + a];
                    v1[j * d + a] = mom * v1[j * d + a] - lr * g;
                    m.w1[j * d + a] += v1[j * d + a];
                }
                vb1[j] = mom * vb1[j] - lr * gh[j];
                m.b1[j] += vb1[j];
            }
        }
    }
    let acc = |idx: &[usize], q: bool| -> f32 {
        if idx.is_empty() {
            return 0.0;
        }
        idx.iter().filter(|&&i| argmax(&if q { m.predict_int8(&x[i]) } else { m.predict(&x[i]) }) == y[i]).count() as f32 / idx.len() as f32
    };
    let mut confusion = vec![vec![0usize; k]; k];
    for &i in &te {
        confusion[y[i]][argmax(&m.predict(&x[i]))] += 1;
    }
    let r = Report { train_acc: acc(&tr, false), test_acc: acc(&te, false), test_acc_int8: acc(&te, true), confusion, train_n: tr.len(), test_n: te.len() };
    Ok((m, r))
}
