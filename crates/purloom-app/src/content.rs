use purloom_gfx::Rect;
use purloom_ui::views::DeviceChainView;
use purloom_ui::{Event, Ui};

use crate::window::WindowArgs;
use crate::workbench::{open_workbench, window_title, Workbench, WorkbenchError};
use crate::{apply_chain_action, sample_chain};

pub enum Content {
    DeviceChain(Box<DeviceChainView>),
    Workbench(Box<Workbench>),
}

pub fn open_content(args: &WindowArgs) -> Result<Content, WorkbenchError> {
    match &args.folder {
        Some(folder) => open_workbench(folder).map(|opened| Content::Workbench(Box::new(opened))),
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
        matches!(self, Self::Workbench(workbench) if workbench.pending_waveforms() > 0)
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
