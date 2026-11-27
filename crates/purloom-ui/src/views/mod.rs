mod arrangement;
mod audio;
mod automation;
mod device_chain;
mod devices;
mod dialogs;
mod graph;
mod graph_move;
mod grip;
mod launcher;
mod layout;
mod mixer;
mod notes;
mod shell;
mod touch;

pub use arrangement::{
    arrangement_layout, ArrangementAction, ArrangementLayout, ArrangementOutput, ArrangementState,
    ArrangementView, ClipEdge, ClipLook, ClipView, ContextTarget, DragPhase, Ghost, NoteMark,
    NotesLook, TrackView, WaveLook, ZOOM_STEP,
};
pub use arrangement::{gain_text, header_name_rect, pan_text, ControlPhase, LoopGrab};
pub use audio::{audio_layout, AudioAction, AudioLayout, AudioState, AudioView};
pub use automation::{
    automation_layout, automation_point, AutomationAction, AutomationLayout, AutomationState,
    AutomationView, LaneLook, PointView, TargetView, AUTOMATION_ROW,
};
pub use device_chain::{
    ChainAction, ChainOutput, ChannelView, ComponentView, Control, DeviceChainView, DeviceView,
    Edit, ModulatorShape, ModulatorView, ParamView, Target,
};
pub use devices::{
    device_chip_visible, panel_control_rect, ChipView, ControlView, DeviceAction, DeviceMode,
    DevicesState, DevicesView, PanelGrid,
};
pub use dialogs::{
    ChooserAction, ChooserEntry, ChooserState, ChooserView, ConfirmButton, ConfirmView, EntryKind,
    ExportAction, ExportState, ExportView, ProjectSettingsAction, ProjectSettingsState,
    ProjectSettingsView, RangeChoice,
};
pub use graph::{
    graph_geometry, graph_port, GraphAction, GraphGeometry, GraphState, GraphView, Inspector,
    InspectorControl, NodeKind, NodeView, PortView, SampleSlot, Signal, WireInspect, WireView,
};
pub use launcher::{
    launcher_body, launcher_cell_rect, launcher_head_buttons, launcher_scene_rect, CellState,
    LaunchCell, LaunchTrack, LauncherAction, LauncherState, LauncherView, SceneRow,
};
pub use layout::{
    auto_columns, layout_geometry, LayoutAction, LayoutGeometry, LayoutState, LayoutView, SlotView,
    SpareView, ToolbarButton, KNOB_CELL_HEIGHT, KNOB_CELL_WIDTH, MAX_COLUMNS, MAX_ROWS,
};
pub use mixer::{
    fader_gain, fader_unit, mixer_strip_rect, page_strip_rect, strip_geometry, MixStrip,
    MixerAction, MixerState, MixerView, StripGeometry,
};
pub use notes::{
    key_name, notes_layout, NoteAction, NoteLook, NotesLayout, NotesOutput, NotesState, NotesView,
    KEY_COUNT, KEY_ROW,
};
pub use notes::{NotePlacement, NotesTool, NotesToolSet, NotesTools};
pub use shell::BrowserAsk;
pub use shell::{
    browser_preview_rect, browser_volume_rect, dock_body, pin_capacity, preview_volume_db,
    preview_volume_position, preview_volume_text, shell_layout, shell_layout_for, AudioChip,
    BrowserAction, BrowserRow, BrowserState, BrowserView, DetailTab, DockAction, DockBody,
    DockView, InputView, InspectorPanelAction, InspectorPanelState, InspectorPanelView, MenuTitle,
    PageView, PagesAction, PagesView, PinAction, PinButton, PinGlyph, PreviewButton, PreviewMark,
    PreviewVolume, RecordPhase, RecordView, RowKind, SelectionView, ShellAction, ShellLayout,
    ShellOutput, ShellParts, ShellState, ShellView, StartAction, StartView, StatusAction,
    StatusView, StripState, StripView, Tone, TransportAction, TransportState, TransportView,
    PREVIEW_VOLUME_FLOOR_DB,
};
pub use shell::{
    AskQuestion, AskUnavailable, AskView, CommandAvailability, CommandBarResponse,
    CommandBarSelection, CommandBarState, CommandBarView, CommandListMode, CommandListView,
    CommandSuggestion,
};
pub use touch::{Pad, Stroke};
