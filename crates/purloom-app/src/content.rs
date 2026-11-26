use purloom_gfx::{Rect, Scene};
use purloom_ui::views::DeviceChainView;
use purloom_ui::{frame_chunks, Event, Ui};

use crate::studio::{Polled, Services};
use crate::window::WindowArgs;
use crate::workbench::{
    locate, opening_key_can_type, opening_pointer_event, Workbench, WorkbenchError,
};
use crate::{apply_chain_action, sample_chain};

const MAX_CHUNKS: usize = 16;

#[derive(Default)]
struct FrameInput {
    stale_ime: bool,
    opening_command_bar: bool,
}

pub enum Content {
    DeviceChain(Box<DeviceChainView>),
    Workbench(Box<Workbench>),
}

pub fn open_content(args: &WindowArgs) -> Result<Content, WorkbenchError> {
    open_content_with(args, Services::headless)
}

pub(crate) fn open_content_with(
    args: &WindowArgs,
    services: impl FnOnce() -> Services,
) -> Result<Content, WorkbenchError> {
    if args.device_chain {
        return Ok(Content::DeviceChain(Box::new(sample_chain())));
    }
    let mut workbench = Workbench::blank(services());
    if let Some(folder) = &args.folder {
        locate(folder)?;
        workbench.open_in_background(folder.clone());
    }
    Ok(Content::Workbench(Box::new(workbench)))
}

impl Content {
    pub fn title(&self) -> String {
        match self {
            Self::DeviceChain(_) => crate::workbench::window_title(None),
            Self::Workbench(workbench) => workbench.title(),
        }
    }

    pub fn loading(&self) -> bool {
        matches!(self, Self::Workbench(workbench)
            if workbench.pending_waveforms() > 0 || workbench.studio().wants_frame())
    }

    pub fn wants_frame(&self) -> bool {
        self.loading() || matches!(self, Self::Workbench(workbench) if workbench.animating())
    }

    pub fn poll(&mut self, now: f64) -> Polled {
        match self {
            Self::DeviceChain(_) => Polled::default(),
            Self::Workbench(workbench) => workbench.poll(now),
        }
    }

    pub fn close_requested(&mut self) -> bool {
        match self {
            Self::DeviceChain(_) => true,
            Self::Workbench(workbench) => workbench.request_close(),
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) {
        self.paint(ui, area, events);
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) -> bool {
        match self {
            Self::DeviceChain(view) => {
                let output = ui.device_chain(area, view);
                let changed = !output.actions.is_empty();
                for action in output.actions {
                    apply_chain_action(view, action);
                }
                changed
            }
            Self::Workbench(workbench) => workbench.frame(ui, area, events).changed,
        }
    }

    fn command_bar_key(&self, event: &Event) -> bool {
        matches!(self, Self::Workbench(workbench) if workbench.is_command_bar_shortcut(event))
    }

    fn paint_frame(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        size: (u32, u32),
        now: f64,
        events: &[Event],
        input: &mut FrameInput,
    ) -> (Scene, bool) {
        if let Self::Workbench(workbench) = self {
            if let Some(opening) = workbench.prepare_input_frame(ui, area) {
                input.stale_ime = true;
                input.opening_command_bar = opening;
            }
        }
        let filtered;
        let events: &[Event] = if input.stale_ime {
            filtered = events
                .iter()
                .filter(|event| {
                    !matches!(event, Event::Ime(_))
                        && !(input.opening_command_bar && opening_pointer_event(event))
                })
                .cloned()
                .collect::<Vec<_>>();
            &filtered
        } else {
            events
        };
        ui.begin_frame(size.0, size.1, now, events);
        let changed = self.paint(ui, area, events);
        (ui.end_frame(), changed)
    }

    pub fn frame(
        &mut self,
        ui: &mut Ui,
        size: (u32, u32),
        scale: f32,
        now: f64,
        events: &[Event],
    ) -> Scene {
        ui.set_scale(scale);
        let area = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
        let queued = match self {
            Self::Workbench(workbench) => {
                if workbench.take_drop_capture() {
                    ui.cancel_capture();
                }
                workbench.take_backlog()
            }
            Self::DeviceChain(_) => Vec::new(),
        };
        let all: Vec<Event> = queued.into_iter().chain(events.iter().cloned()).collect();
        let (chunks, rest) = match self {
            Self::Workbench(_) => frame_chunks(&all, MAX_CHUNKS),
            Self::DeviceChain(_) => (vec![&all[..]], &[][..]),
        };
        if let Self::Workbench(workbench) = self {
            workbench.keep_backlog(rest.to_vec());
        }
        let mut input = FrameInput::default();
        let mut paired_text = false;
        let mut frame = None;
        for mut chunk in chunks {
            if std::mem::take(&mut paired_text) && matches!(chunk.first(), Some(Event::Text(_))) {
                chunk = &chunk[1..];
            }
            if let Some((key, prefix)) = chunk
                .split_last()
                .filter(|(key, _)| self.command_bar_key(key))
            {
                let closing =
                    matches!(self, Self::Workbench(workbench) if workbench.command_bar_closing());
                if !prefix.is_empty() || closing {
                    let _ = self.paint_frame(ui, area, size, now, prefix, &mut input);
                    chunk = std::slice::from_ref(key);
                }
                if self.command_bar_key(key) {
                    if let Self::Workbench(workbench) = self {
                        workbench.open_command_bar();
                    }
                    paired_text = opening_key_can_type(key);
                    frame = None;
                    continue;
                }
            }
            frame = Some(self.paint_frame(ui, area, size, now, chunk, &mut input));
            if let Self::Workbench(workbench) = self {
                paired_text = workbench.take_command_bar_text_pair();
            }
        }
        if paired_text {
            if let Self::Workbench(workbench) = self {
                workbench.consume_command_bar_text();
            }
        }
        let (drawn, changed) =
            frame.unwrap_or_else(|| self.paint_frame(ui, area, size, now, &[], &mut input));
        let scene = if changed {
            self.paint_frame(ui, area, size, now, &[], &mut input).0
        } else {
            drawn
        };
        if input.opening_command_bar {
            if let Self::Workbench(workbench) = self {
                workbench.drop_opening_pointer_backlog();
            }
        }
        scene
    }
}
