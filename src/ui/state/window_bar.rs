//! What a [`WindowBar`](crate::ui::WindowBar) asks of its window, done once the frame is drawn.

use super::UiState;
use crate::AureaResult;
use crate::render::Rect;
use crate::ui::state::WidgetId;
use crate::window::Window;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarAsk {
    Move,
    Minimize,
    Maximize(bool),
    Menu,
    Close,
}

impl BarAsk {
    fn run(self, window: &Window) -> AureaResult<()> {
        match self {
            Self::Move => window.start_move(),
            Self::Minimize => window.minimize(),
            Self::Maximize(on) => window.set_maximized(on),
            Self::Menu => window.show_window_menu(),
            Self::Close => {
                window.request_close();
                Ok(())
            }
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct BarState {
    /// A bar was drawn this frame.
    pub(crate) shown: bool,
    pub(crate) ask: Option<BarAsk>,
    /// The maximize button this frame, and the one the window knows.
    pub(crate) maximize: Option<Rect>,
    told: Option<Rect>,
    /// The window's state when it was last asked.
    pub(crate) maximized: bool,
    pub(crate) fullscreen: bool,
}

impl BarState {
    pub(super) fn begin(&mut self) {
        self.shown = false;
        self.maximize = None;
    }

    /// Whether the bar now shows an old state.
    fn sync(&mut self, window: &Window) -> bool {
        if let Some(ask) = self.ask.take()
            && let Err(e) = ask.run(window)
        {
            log::debug!("window bar {ask:?}: {e}");
        }
        if self.maximize != self.told {
            self.told = self.maximize;
            if let Err(e) = window.set_maximize_area(self.maximize) {
                log::debug!("maximize button: {e}");
            }
        }
        if !self.shown {
            return false;
        }
        let was = (self.maximized, self.fullscreen);
        (self.maximized, self.fullscreen) = (window.is_maximized(), window.is_fullscreen());
        was != (self.maximized, self.fullscreen)
    }
}

impl<Id: WidgetId> UiState<Id> {
    /// The window takes the pointer to drag itself: the press is over, and its release may never
    /// come.
    pub(crate) fn move_window(&mut self) {
        self.cancel_press();
        self.pointer_down = false;
        self.bar.ask = Some(BarAsk::Move);
    }

    pub(super) fn sync_bar(&mut self, window: &Window) {
        self.wants_frame |= self.bar.sync(window);
    }
}
