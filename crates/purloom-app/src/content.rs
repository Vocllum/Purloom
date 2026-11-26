use purloom_gfx::{Rect, Scene};
use purloom_ui::views::DeviceChainView;
use purloom_ui::{frame_chunks, Event, Ui};

use crate::studio::{Polled, Services};
use crate::window::WindowArgs;
use crate::workbench::{locate, Workbench, WorkbenchError};
use crate::{apply_chain_action, sample_chain};

const MAX_CHUNKS: usize = 16;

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

    fn settle_tool_change(&mut self, ui: &mut Ui, area: Rect, size: (u32, u32), now: f64) {
        let pending = match self {
            Self::Workbench(workbench) => workbench.tool_change_pending(),
            Self::DeviceChain(_) => false,
        };
        if pending {
            ui.begin_frame(size.0, size.1, now, &[]);
            self.paint(ui, area, &[]);
            let _ = ui.end_frame();
        }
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
        let (last, earlier) = chunks
            .split_last()
            .map_or((&[][..], &[][..]), |(last, earlier)| (*last, earlier));
        self.settle_tool_change(ui, area, size, now);
        for chunk in earlier {
            ui.begin_frame(size.0, size.1, now, chunk);
            self.paint(ui, area, chunk);
            let _ = ui.end_frame();
            self.settle_tool_change(ui, area, size, now);
        }
        ui.begin_frame(size.0, size.1, now, last);
        let changed = self.paint(ui, area, last);
        let drawn = ui.end_frame();
        if !changed {
            return drawn;
        }
        ui.begin_frame(size.0, size.1, now, &[]);
        self.paint(ui, area, &[]);
        ui.end_frame()
    }
}
