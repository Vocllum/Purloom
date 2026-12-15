function require(file, name) {
    required["tests/" file, name] = 1
    total++
}

function fail(reason) {
    print "Delivery evidence: " reason
    failed = 1
}

BEGIN {
    if (scope != "workspace" && scope != "app") {
        fail("specify scope=workspace or scope=app")
        exit 2
    }
    require("app_integration_suite.rs", "a3_recording_take::recording_guard::recording_pdc::count_in::eight_bars_without_ui_polls_keep_the_exact_audible_take")
    require("app_integration_suite.rs", "crash_recovery_live::recovery_escape_then_save_as_and_reopen_preserves_both_versions_and_audio")
    require("e2e_v2_suite/main.rs", "production_flow::production_flow_import_edit_mute_undo_reopen_and_deliver_native_pcm")
    require("e2e_v2_suite/main.rs", "audio_clip_mute::audio_clip_dock_mute_preserves_its_neighbor_settings_and_saved_undoable_audio")
    require("e2e_v2_suite/main.rs", "mpe_render::piano_roll_pitch_bend_changes_only_its_voice_in_export_after_save_and_undo")
    require("native_clap_delivery.rs", "n3u_pending_insert_cannot_publish_a_dry_master_or_track_print")
    require("native_clap_delivery.rs", "saved_insert_v2_manual_scan_delivers_verified_gain_on_two_distinct_tracks")
    require("native_instrument_delivery.rs", "isolated_vst3_print_survives_reopening_and_master_export_without_the_plugin")
    require("production_signal_contract.rs", "native_song_preserves_trim_position_and_send_tap_in_the_delivered_pcm")
    if (scope == "workspace") {
        require("clip_mute.rs", "live_clip_mute_retargets_a_full_overlap_without_dropping_pending_releases")
        require("clip_mute_retirement.rs", "a_mid_seam_switch_blends_the_neighbor_envelope_up_to_the_raw_comp_cut")
        require("clip_mute_retirement.rs", "muted_live_warp_retires_its_pcm_and_voice_without_another_plan_swap")
        require("launcher_mute_live.rs", "launcher_mute_keeps_phase_across_loop_wraps_and_never_attenuates_incoming_audio")
        require("warp_continuity.rs", "pitched_warp_keeps_phase_when_recompiled_through_full_plan_or_one_bus")
    }
}

$1 == "Running" {
    suite = $2
    running = 0
}

!running && $1 == "running" && $2 ~ /^[0-9]+$/ {
    running = $2
}

$1 == "test" && $3 == "..." && ((suite, $2) in required) {
    if (!running || $4 != "ok" || NF != 4)
        fail(suite ": " $2 " not run successfully")
    pending[suite, $2]++
}

$1 == "test" && $2 == "result:" {
    for (id in pending) {
        split(id, pair, SUBSEP)
        if (pair[1] != suite || NF < 14 || $3 != "ok." || $4 !~ /^[1-9][0-9]*$/ ||
            $6 != 0 || $4 + $8 != running || $12 != 0)
            fail("incomplete suite: " pair[1])
        seen[id] += pending[id]
        delete pending[id]
    }
    suite = ""
    running = 0
}

END {
    for (id in required) {
        split(id, pair, SUBSEP)
        if (seen[id] != 1 || (id in pending))
            fail("expected once: " pair[1] " " pair[2])
    }
    if (failed)
        exit 1
    print "Delivery evidence: " total " named checks passed (" scope ")"
}
