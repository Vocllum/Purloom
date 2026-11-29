use std::hint::black_box;

use purloom_dsp::DenormalGuard;

#[cfg(target_arch = "x86_64")]
#[allow(deprecated)]
fn read_fp_control() -> u64 {
    // SAFETY: x86_64 guarantees SSE2 support for reading MXCSR.
    u64::from(unsafe { core::arch::x86_64::_mm_getcsr() })
}

#[cfg(target_arch = "aarch64")]
fn read_fp_control() -> u64 {
    let val: u64;
    // SAFETY: Reading FPCR is always valid on AArch64.
    unsafe {
        core::arch::asm!("mrs {}, fpcr", out(reg) val, options(nomem, nostack));
    }
    val
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn read_fp_control() -> u64 {
    0
}

#[test]
fn denormal_guard_flushes_subnormals_and_restores_exact_register_on_drop() {
    let subnormal_outside = black_box(f32::MIN_POSITIVE) * black_box(0.25_f32);
    if DenormalGuard::is_hardware_backed() {
        assert!(
            subnormal_outside != 0.0 && subnormal_outside.is_subnormal(),
            "expected baseline subnormal outside guard, got {subnormal_outside:e}"
        );
    }

    // Read FP control immediately before entering the guard so any sticky status
    // flags raised while producing `subnormal_outside` are included in `before`.
    let before = read_fp_control();
    {
        let guard = DenormalGuard::enter();
        assert_eq!(guard.saved_register(), before);

        let produced = black_box(f32::MIN_POSITIVE) * black_box(0.25_f32);
        let consumed = black_box(subnormal_outside) + black_box(0.0_f32);
        if DenormalGuard::is_hardware_backed() {
            assert_eq!(
                produced, 0.0,
                "FTZ should flush subnormal result to 0.0 inside guard, got {produced:e}"
            );
            assert_eq!(
                consumed, 0.0,
                "DAZ/FTZ should flush subnormal input to 0.0 inside guard, got {consumed:e}"
            );
        }
    }

    let after = read_fp_control();
    assert_eq!(
        after, before,
        "FP control register must be restored identically on Drop"
    );

    if DenormalGuard::is_hardware_backed() {
        let restored_subnormal = black_box(f32::MIN_POSITIVE) * black_box(0.25_f32);
        assert!(
            restored_subnormal.is_subnormal(),
            "subnormals should work normally again after guard drops"
        );
    }
}

#[test]
fn nested_denormal_guards_preserve_ftz_until_outermost_drop() {
    let baseline = read_fp_control();
    {
        let outer = DenormalGuard::enter();
        assert_eq!(outer.saved_register(), baseline);
        let outer_reg = read_fp_control();

        {
            let inner = DenormalGuard::enter();
            assert_eq!(inner.saved_register(), outer_reg);
            let inner_prod = black_box(f32::MIN_POSITIVE) * black_box(0.25_f32);
            if DenormalGuard::is_hardware_backed() {
                assert_eq!(inner_prod, 0.0);
            }
        }

        // After inner drops, outer guard must still keep FTZ+DAZ active.
        assert_eq!(read_fp_control(), outer_reg);
        let still_flushed = black_box(f32::MIN_POSITIVE) * black_box(0.25_f32);
        if DenormalGuard::is_hardware_backed() {
            assert_eq!(
                still_flushed, 0.0,
                "outer guard must remain active after inner guard drops"
            );
        }
    }

    assert_eq!(
        read_fp_control(),
        baseline,
        "outermost drop must restore exact baseline register"
    );
}
