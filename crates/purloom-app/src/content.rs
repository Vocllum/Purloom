use purloom_gfx::Rect;
use purloom_ui::views::DeviceChainView;
use purloom_ui::{Event, Ui};

use crate::studio::{Polled, Services, Studio};
use crate::window::WindowArgs;
use crate::workbench::{window_title, Workbench, WorkbenchError};
use crate::{apply_chain_action, sample_chain};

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
    match &args.folder {
        Some(folder) => Studio::open_folder(folder, services())
            .map(|studio| Content::Workbench(Box::new(Workbench::from_studio(studio)))),
        None => Ok(Content::DeviceChain(Box::new(sample_chain()))),
    }
}

impl Content {
    pub fn title(&self) -> String {
        match self {
            Self::DeviceChain(_) => window_title(None),
            Self::Workbench(workbench) => window_title(Some(workbench.folder())),
        }
    }

    pub fn loading(&self) -> bool {
        matches!(self, Self::Workbench(workbench)
            if workbench.pending_waveforms() > 0 || workbench.studio().wants_frame())
    }

    pub fn poll(&mut self, now: f64) -> Polled {
        match self {
            Self::DeviceChain(_) => Polled::default(),
            Self::Workbench(workbench) => workbench.poll(now),
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) {
        match self {
            Self::DeviceChain(view) => {
                let output = ui.device_chain(area, view);
                for action in output.actions {
                    apply_chain_action(view, action);
                }
            }
            Self::Workbench(workbench) => {
                workbench.draw(ui, area, events);
            }
        }
    }
}
