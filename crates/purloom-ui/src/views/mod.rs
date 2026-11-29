pub mod arrangement;
pub mod audio;
pub mod automation;
pub mod device_chain;
pub mod devices;
pub mod dialogs;
pub mod graph;
pub mod graph_move;
mod grip;
pub mod launcher;
pub mod layout;
pub mod mixer;
pub mod notes;
pub mod shell;
pub mod touch;

pub use arrangement::{
    action_bar_rect, action_bar_width, arrangement_layout, clamp_lane_height, clamp_track_height,
    classify_wheel_nav, cursor_anchored_zoom, docked_arrangement_layout,
    draw_back_to_arranger_pill, draw_container_frame, draw_fade_overlays, draw_gain_strip,
    draw_global_restore_cue, draw_latency_chip, draw_link_decorations, draw_loop_seams,
    draw_make_unique_banner, draw_override_scrim, draw_quantize_ring, draw_range_action_bar,
    draw_range_overlay, draw_tool_bar, edge_handle_width, fade_in_handle_rect,
    fade_out_handle_rect, fit_project, gain_line_y, gain_text, header_name_rect, is_peek_click,
    pan_text, pick_clip_zone, resolve_body_drag_chord, y_to_gain_db, zoom_at_playhead,
    zoom_to_selection, ArrangeTool, ArrangementAction, ArrangementLayout, ArrangementOutput,
    ArrangementState, ArrangementView, ClipEdge, ClipLinkBadge, ClipLook, ClipView, ClipViewV2,
    ClipZone, ClipZoneGeometry, ContainerChildPreview, ContainerLook, ContextTarget, ControlPhase,
    DockedArrangementAction, DockedArrangementLayout, DockedArrangementOutput,
    DockedArrangementView, DragChordMode, DragPhase, FadeView, Ghost, LaneKind, LatencyBadgeView,
    LoopGrab, MonitorModeView, MotionPolicy, NavMotion, NavStep, NoteMark, NotesLook,
    RangeBarAction, RangeSelection, ShareView, TrackBand, TrackBandMetrics, TrackBands, TrackKey,
    TrackKindView, TrackView, TrackViewV2, WaveLook, WheelNavIntent, WheelSource,
    DEFAULT_SUB_LANE_HEIGHT, DEFAULT_TRACK_HEIGHT, MAX_SUB_LANE_HEIGHT, MAX_TRACK_HEIGHT,
    MIN_SUB_LANE_HEIGHT, MIN_TRACK_HEIGHT, OVERRIDE_SCRIM_ALPHA, ZOOM_STEP,
};
pub use audio::{
    audio_layout, clamp_clip_gain_db, clamp_fade_curve, clip_fade_handles, effective_fade_lengths,
    eval_fade_gain, gain_db_to_linear, gain_db_to_y, pick_audio_zone,
    y_to_gain_db as audio_y_to_gain_db, AudioAction, AudioClipAction, AudioClipView, AudioHitZone,
    AudioLayout, AudioState, AudioView, ClipFade, StereoWaveLook, StretchAlgorithm, WarpMarker,
    WarpOverlay, WaveSample, CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB, STEREO_SPLIT_MIN_HEIGHT,
    WARP_MAP_UNAVAILABLE_TEXT, WARP_STRIP_HEIGHT,
};
pub use automation::{
    automation_layout, automation_point, clamp_tension, eval_segment, eval_segment_unit,
    sample_segment_points, segment_tension_handle, snap_automation_tick, AutomationAction,
    AutomationLayout, AutomationOverrideState, AutomationState, AutomationView,
    CurvedAutomationAction, CurvedPointView, LaneLook, PointView, SegmentCurve,
    StackedAutomationView, StackedLaneView, TargetView, AUTOMATION_ROW, REARM_LABEL,
    STACKED_LANE_HEADER_HEIGHT, STACKED_LANE_MIN_HEIGHT,
};
pub use device_chain::{
    apply_transfer_curve, combined_mod_range, effective_telemetry_value, mod_ring_span,
    sanitize_depth, sanitize_unit, visible_mod_rings, AutoLatch, ChainAction, ChainOutput,
    ChainOwner, ChannelView, ComponentView, Control, DataChainAction, DataChainOutput,
    DataChainState, DataDeviceChainView, DataDevicePanel, DataParamSlot, DeviceChainView,
    DeviceKey, DeviceView, Edit, ModAction, ModArcSpan, ModAssignMode, ModDepthDrag, ModKnobReply,
    ModKnobSpec, ModRate, ModRingView, ModRouteKey, ModRouteRef, ModScope, ModSourceKey,
    ModSourceSlot, ModTransferCurve, ModulatorShape, ModulatorView, ParamKeyView, ParamView,
    Target, TelemetrySlot, VoiceAggregation, MAX_VISIBLE_MOD_RINGS, MOD_DEPTH_DRAG_PIXELS,
};
pub use devices::{
    device_chip_visible, panel_control_rect, ChipView, CompileStateView, ControlView, DeviceAction,
    DeviceCardRects, DeviceCardView, DeviceKindView, DeviceMode, DeviceRackAction,
    DeviceRackOutput, DeviceRackState, DeviceRackView, DevicesState, DevicesView, LatencyView,
    PanelGrid, ParamControlView, PluginStatusView, RevChip, WidthClass,
};
pub use dialogs::{
    AudioMidiSettingsView, ChooserAction, ChooserEntry, ChooserState, ChooserView, ConfirmButton,
    ConfirmView, EntryKind, ExportAction, ExportState, ExportView, ExtensionCardView,
    ExtensionContribution, ExtensionStatus, ExtensionTier, ExtensionsAction, ExtensionsPanelState,
    ExtensionsSettingsView, ExtensionsSubTab, GeneralSettingsView, MidiPortView, PreferencesAction,
    PreferencesState, PreferencesTab, PreferencesView, ProjectSettingsAction, ProjectSettingsState,
    ProjectSettingsView, RangeChoice, ShortcutRowView, ShortcutsSettingsView, ThemeSettingsView,
    ThemeSubTab,
};
pub use graph::{
    auto_insert_preview, evaluate_port_compat, graph_geometry, graph_geometry_v2, graph_port,
    AutoInsertKind, AutoInsertPreview, ConversionBadge, GraphAction, GraphAction2,
    GraphCompileSummaryView, GraphGeometry, GraphGeometry2, GraphNodeKind, GraphOutput2,
    GraphState, GraphState2, GraphView, GraphView2, Inspector, InspectorControl, NodeKey, NodeKind,
    NodeMove, NodeView, NodeView2, PortCompat, PortDir, PortRef, PortView, PortView2, RateView,
    SampleSlot, Signal, SuiteCrumb, WireInspect, WireKey, WireView, WireView2,
};
pub use graph_move::{
    sanitize_position, snap_world_point, GraphCamera, GraphLod, MarqueeRect, MultiCarry,
    MultiCarryEntry, MAX_ZOOM, MIN_ZOOM, NODE_SNAP_PX, POSITION_LIMIT, ZOOM_STEP_FACTOR,
};
pub use launcher::{
    docked_cell_widget_id, docked_launcher_cell_rect, docked_launcher_content_width,
    docked_scene_column_x, launcher_body, launcher_cell_rect, launcher_cell_widget_id,
    launcher_head_buttons, launcher_scene_rect, step_launcher_focus, CellState, CellVisualState,
    DockedLauncherAction, DockedLauncherOutput, DockedLauncherState, DockedLauncherView,
    DockedTrackInfo, LaunchCell, LaunchCellV2, LaunchTrack, LauncherAction, LauncherDockMode,
    LauncherState, LauncherView, PendingKind, PendingLaunchView, PlaybackOwner, SceneColumn,
    SceneRow, TrackPlaybackArbitration, DOCKED_CELL_INSET_X, DOCKED_CELL_INSET_Y,
    DOCKED_DEFAULT_WIDTH, DOCKED_SCENE_WIDTH, DOCKED_SPLITTER_WIDTH, DOCKED_STOP_WIDTH,
};
pub use layout::{
    auto_columns, clamp_resize_span, find_first_fit, layout_geometry, surface_collision,
    surface_geometry, CellSpan, DesignerMode, ExposeTrayItem, LayoutAction, LayoutGeometry,
    LayoutState, LayoutView, SlotView, SpareView, SurfaceAction, SurfaceCellKey,
    SurfaceDesignerOutput, SurfaceDesignerState, SurfaceDesignerView, SurfaceGeometry,
    SurfacePlacementCheck, SurfaceSlot, SurfaceTelemetry, SurfaceWidgetKind, ToolbarButton,
    KNOB_CELL_HEIGHT, KNOB_CELL_WIDTH, MAX_COLUMNS, MAX_ROWS,
};
pub use mixer::{
    channel_strip_layout, console_layout, cue_strip_layout, fader_gain, fader_unit,
    format_db_readout, format_gain_db_short, format_gain_db_tabular, format_lufs_readout,
    format_pdc_badge, format_pdc_detail, format_stereo_width, master_strip_layout,
    mixer_strip_rect, page_strip_rect, segmented_db_to_unit, segmented_gain_to_unit,
    segmented_unit_to_db, segmented_unit_to_gain, strip_geometry, visible_console_strips,
    ChannelStripLayout, ChannelStripView, ConsoleLayout, ConsoleStripSlot, CueStripLayout,
    CueStripView, GroupBracketSpan, InsertSlotLayout, InsertSlotView, MasterStripLayout,
    MasterStripView, MeterTelemetry, MixStrip, MixerAction, MixerConsoleAction, MixerConsoleState,
    MixerConsoleView, MixerDeviceKey, MixerSection, MixerState, MixerTrackKey, MixerView,
    MonitorMode, PdcLatency, SectionVisibility, SendRowLayout, SendSlotView, SendTap, StripDensity,
    StripGeometry, StripKind, FADER_MAX_DB, FADER_MIN_DB, FADER_SCALE_MARKS_DB, FADER_UNITY_DB,
    FADER_UNITY_UNIT, PEAK_HOLD_DECAY_DB_PER_SEC, PEAK_HOLD_SECONDS,
};
pub use notes::{
    clamp_key_row_height, cull_sorted_notes, expr_lane_availability, key_name, note_in_tick_window,
    notes_layout, simplify_expr_points, visible_tick_window, ExprLaneAvailability, ExprLaneKind,
    ExprPoint, ExprSegShape, GhostNoteLook, KeyAxis, KeyFoldMode, NoteAction, NoteExprData,
    NoteLayer, NoteLook, NotePlacement, NotesLayout, NotesOutput, NotesState, NotesTool,
    NotesToolSet, NotesTools, NotesView, PianoRollAction, PianoRollOutput, PianoRollView,
    ScaleSpec, KEY_COUNT, KEY_ROW, KEY_ROW_MAX, KEY_ROW_MIN, NOTE_LABEL_MIN_HEIGHT,
    NOTE_LABEL_MIN_WIDTH,
};
pub use shell::{
    browser_preview_rect, browser_volume_rect, clamp_peek_rect, dock_body, dock_node_widget_id,
    footer_fit_ids, footer_toolbar_fit, pin_capacity, plan_breadcrumb_slots, preview_volume_db,
    preview_volume_position, preview_volume_text, resolve_page_nav, resolve_page_nav_event,
    shell_layout, shell_layout_for, should_open_peek, should_open_peek_from_event, strip_pins_fit,
    transport_fit_ids, transport_toolbar_fit, AskQuestion, AskUnavailable, AskView, AudioChip,
    BreadcrumbAction, BreadcrumbSlot, BrowserAction, BrowserAsk, BrowserRow, BrowserState,
    BrowserView, ChromeAction, CommandAvailability, CommandBarResponse, CommandBarSelection,
    CommandBarState, CommandBarView, CommandListMode, CommandListView, CommandSuggestion,
    CrumbView, DetailTab, DockAction, DockBody, DockEdge, DockError, DockLayout, DockNode,
    DockNodeId, DockNodeSnapshot, DockOp, DockSnapshot, DockTree, DockView, DockedPeekRecord,
    DropTarget, EngineInfoView, FittedItem, FooterAction, FooterExtensionSlot, FooterPanelToggles,
    FooterView, InputView, InspectorPanelAction, InspectorPanelState, InspectorPanelView,
    MenuTitle, NavAction, NavMouseButton, PageCrumb, PageNavCommand, PageNavKey, PageNavTrigger,
    PageStack, PageView, PagesAction, PagesView, PaneHeader, PaneHost, PaneId, PaneKind,
    PeekAnchor, PeekCard, PeekCardAction, PeekCardState, PeekError, PeekId, PeekStack, PeekTarget,
    PeekTriggerInput, PinAction, PinButton, PinGlyph, PreviewButton, PreviewMark, PreviewVolume,
    RecordPhase, RecordView, ResponsiveShellPlan, RowKind, SelectionView, ShellAction, ShellChrome,
    ShellFrameLayout, ShellLayout, ShellNavOutput, ShellNavState, ShellOutput, ShellParts,
    ShellState, ShellView, SolvedLeaf, SplitSize, SplitterHandle, StartAction, StartView,
    StatusAction, StatusView, StripState, StripView, Tone, ToolbarFit, ToolbarFitResult,
    ToolbarItem, TransportAction, TransportState, TransportView, ViewportBreakpoint, WindowId,
    BREAKPOINT_COMPACT, BREAKPOINT_STANDARD, BREAKPOINT_WIDE, INSPECTOR_DEFAULT_WIDTH,
    INSPECTOR_STANDARD_WIDTH, LIBRARY_DEFAULT_WIDTH, MAX_FLOATING_PEEKS, MAX_PAGE_HISTORY,
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, PEEK_ALT_CLICK_MAX_TRAVEL, PEEK_DEFAULT_HEIGHT,
    PEEK_DEFAULT_WIDTH, PEEK_HEADER_HEIGHT, PEEK_MIN_HEIGHT, PEEK_MIN_WIDTH,
    PREVIEW_VOLUME_FLOOR_DB, SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH,
};
pub use touch::{Pad, Stroke};
