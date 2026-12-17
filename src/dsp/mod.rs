pub mod filter;
pub mod fx;
pub mod halfband;
pub mod master;
pub mod modulators;
pub mod oversample;
pub mod patch;
mod quality;
pub mod resample;
pub mod synth;
pub mod wavetable;

/// Profil de qualité du rendu : l'export prend toujours `EXPORT`, le direct `MAXIMALE`
/// (défaut) ou `ECONOME` (réglage audio).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Profil {
    /// bloc de modulation (échantillons) : 1 = modulations à chaque échantillon
    pub cb: usize,
    /// points du noyau sinc des samples (oscillateur Sample, Sampler, pads)
    pub taps: usize,
    /// filtres qui saturent : ×4 (sinon ×2)
    pub filt_x4: bool,
    /// Distortion : ×8 (sinon ×4)
    pub dist_x8: bool,
}

impl Profil {
    pub const EXPORT: Profil = Profil { cb: 1, taps: 64, filt_x4: true, dist_x8: true };
    pub const MAXIMALE: Profil = Profil { cb: 4, taps: 64, filt_x4: true, dist_x8: true };
    pub const ECONOME: Profil = Profil { cb: 8, taps: 32, filt_x4: true, dist_x8: true };
    /// Profil direct choisi dans les réglages (0 = Maximale, 1 = Économe).
    pub fn live(eco: bool) -> Profil {
        if eco { Profil::ECONOME } else { Profil::MAXIMALE }
    }
}

/// Exécute `f` avec flush-to-zero + denormals-are-zero (comme le callback audio),
/// puis restaure l'état du thread appelant (même en cas de panique).
/// Sert aux rendus hors callback : export, bibliothèque, tests.
pub fn sans_denormaux<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(target_arch = "x86_64")]
    #[allow(deprecated)]
    {
        use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
        struct Restaure(u32);
        impl Drop for Restaure {
            fn drop(&mut self) {
                unsafe { _mm_setcsr(self.0) }
            }
        }
        let _g = unsafe {
            let old = _mm_getcsr();
            _mm_setcsr(old | 0x8040); // FTZ + DAZ
            Restaure(old)
        };
        f()
    }
    #[cfg(not(target_arch = "x86_64"))]
    f()
}

#[cfg(test)]
mod tests {
    #[test]
    fn denormaux_coupes_puis_restaures() {
        use std::hint::black_box as bb;
        let tiny = bb(1e-39f32); // sous-normal
        let avant = bb(tiny) * bb(1.0f32);
        let dedans = super::sans_denormaux(|| bb(tiny) * bb(1.0f32));
        let apres = bb(tiny) * bb(1.0f32);
        assert!(avant != 0.0);
        assert_eq!(dedans, 0.0);
        assert!(apres != 0.0);
    }
}
