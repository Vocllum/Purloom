use core::marker::PhantomData;

#[cfg(target_arch = "x86_64")]
const MXCSR_FTZ: u32 = 0x8000;
#[cfg(target_arch = "x86_64")]
const MXCSR_DAZ: u32 = 0x0040;
#[cfg(target_arch = "aarch64")]
const FPCR_FZ: u64 = 1 << 24;

/// Zero-allocation RAII guard that enables hardware flush-to-zero (FTZ) and
/// denormals-are-zero (DAZ) on the current thread and restores the exact
/// previous floating-point control register on [`Drop`].
///
/// Nesting is safe: an inner guard saves and restores the outer guard's state,
/// leaving FTZ/DAZ enabled until the outermost guard drops.
#[derive(Debug)]
pub struct DenormalGuard {
    #[cfg(target_arch = "x86_64")]
    saved: u32,
    #[cfg(target_arch = "aarch64")]
    saved: u64,
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    saved: u64,
    _not_send: PhantomData<*mut ()>,
}

impl DenormalGuard {
    /// Enters a denormal-flushing scope on the current thread.
    #[inline]
    #[must_use]
    pub fn enter() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            // SAFETY: x86_64 guarantees SSE2 support, so reading and writing the
            // per-thread MXCSR control register is always valid.
            #[allow(deprecated)]
            let saved = unsafe { core::arch::x86_64::_mm_getcsr() };
            #[allow(deprecated)]
            unsafe {
                core::arch::x86_64::_mm_setcsr(saved | MXCSR_FTZ | MXCSR_DAZ);
            }
            Self {
                saved,
                _not_send: PhantomData,
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            let saved: u64;
            // SAFETY: Reading and writing the per-thread FPCR register on AArch64
            // only affects floating-point rounding/flush mode on this thread.
            unsafe {
                core::arch::asm!("mrs {}, fpcr", out(reg) saved, options(nomem, nostack));
                core::arch::asm!(
                    "msr fpcr, {}",
                    in(reg) (saved | FPCR_FZ),
                    options(nomem, nostack)
                );
            }
            Self {
                saved,
                _not_send: PhantomData,
            }
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            Self {
                saved: 0,
                _not_send: PhantomData,
            }
        }
    }

    /// Returns `true` when hardware FTZ/DAZ register control is active on this target.
    #[inline]
    #[must_use]
    pub const fn is_hardware_backed() -> bool {
        cfg!(any(target_arch = "x86_64", target_arch = "aarch64"))
    }

    /// Returns the raw floating-point control register value captured before entering.
    #[inline]
    #[must_use]
    pub const fn saved_register(&self) -> u64 {
        self.saved as u64
    }
}

impl Drop for DenormalGuard {
    #[inline]
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        {
            // SAFETY: Restores the exact MXCSR captured when this guard was entered
            // on the same thread (`DenormalGuard` is `!Send`).
            #[allow(deprecated)]
            unsafe {
                core::arch::x86_64::_mm_setcsr(self.saved);
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // SAFETY: Restores the exact FPCR captured when this guard was entered
            // on the same thread (`DenormalGuard` is `!Send`).
            unsafe {
                core::arch::asm!(
                    "msr fpcr, {}",
                    in(reg) self.saved,
                    options(nomem, nostack)
                );
            }
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            let _ = self.saved;
        }
    }
}
