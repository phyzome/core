// Phase-continuous 48 kHz fixtures, shared by detector and PCM16 CLI tests.
pub fn perturbed(mut check: impl FnMut(&[i32], Vec<[f32; 2]>)) {
    for (base, key) in [(110., 45), (440., 69), (880., 81)] {
        // Descend from 880 Hz to stay inside the analysis band.
        let sign = if key == 81 { -1 } else { 1 };
        for jitter in [5., 10.] {
            for snr in [30., 20.] {
                for offsets in [
                    &[0, 1][..],
                    &[0, 2],
                    &[0, 12],
                    &[0, 2, 4, 5, 7, 9, 7, 5, 4, 2],
                ] {
                    eprintln!("{base} Hz ±{jitter} cents {snr} dB {offsets:?}");
                    let keys: Vec<_> = offsets.iter().map(|n| key + sign * n).collect();
                    let mut seed = 719_u32;
                    let mut random = || {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        2. * f64::from(seed) / f64::from(u32::MAX) - 1.
                    };
                    // Uniform noise RMS = peak / sqrt(3); sine RMS = peak / sqrt(2).
                    let noise = 1.5_f64.sqrt() * 10_f64.powf(-snr / 20.);
                    let mut phase = 0_f64;
                    let mut audio = Vec::new();
                    for &k in &keys {
                        for _ in 0..if keys.len() == 2 { 20 } else { 10 } {
                            let cents = f64::from(k - key) * 100. + jitter * random();
                            let hz = base * (cents / 1200.).exp2();
                            for _ in 0..480 {
                                phase += std::f64::consts::TAU * hz / 48000.;
                                audio.push([(0.5 * (phase.sin() + noise * random())) as f32; 2]);
                            }
                        }
                    }
                    check(&keys, audio);
                }
            }
        }
    }
}
