//! App lifecycle: turn SDL window/app events into suspend and resume, once per transition.
//! webOS sends SDL_APP_* (0x103..0x106) and/or window HIDDEN/MINIMIZED/SHOWN/RESTORED when the app goes to the
//! background (Home, another app, input switch) and comes back. Which ones LG's SDL fork sends is logged on the TV.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Life { Suspend, Resume }

pub const SDL_WINDOWEVENT: u32 = 0x200;
/// The window event id (SDL_WindowEvent.event, byte 12 of the event).
pub fn window_event_id(ev: &[u8; 64]) -> u8 { ev[12] }

/// Pure mapping from one event to a lifecycle hint (FOCUS_LOST/GAINED are not treated as background: the
/// webOS volume and settings popups take focus while the app stays visible).
pub fn hint(ty: u32, win_ev: u8) -> Option<Life> {
    match ty {
        0x103 | 0x104 => Some(Life::Suspend),
        0x105 | 0x106 => Some(Life::Resume),
        SDL_WINDOWEVENT => match win_ev {
            2 | 7 => Some(Life::Suspend), // HIDDEN, MINIMIZED
            1 | 9 => Some(Life::Resume),  // SHOWN, RESTORED
            _ => None,
        },
        _ => None,
    }
}

#[derive(Default)]
pub struct Lifecycle { pub suspended: bool }
impl Lifecycle {
    /// Some(..) only when the state actually changes (several events arrive per transition).
    pub fn on(&mut self, ty: u32, win_ev: u8) -> Option<Life> {
        match hint(ty, win_ev)? {
            Life::Suspend if !self.suspended => { self.suspended = true; Some(Life::Suspend) }
            Life::Resume if self.suspended => { self.suspended = false; Some(Life::Resume) }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transitions_once() {
        let mut l = Lifecycle::default();
        assert_eq!(l.on(SDL_WINDOWEVENT, 1), None); // SHOWN at start: already foreground
        assert_eq!(l.on(SDL_WINDOWEVENT, 13), None); // focus lost: ignored
        assert_eq!(l.on(0x103, 0), Some(Life::Suspend));
        assert_eq!(l.on(0x104, 0), None);
        assert_eq!(l.on(SDL_WINDOWEVENT, 2), None);
        assert_eq!(l.on(SDL_WINDOWEVENT, 12), None); // focus gained alone does not resume
        assert_eq!(l.on(0x105, 0), Some(Life::Resume));
        assert_eq!(l.on(SDL_WINDOWEVENT, 1), None);
        assert_eq!(l.on(SDL_WINDOWEVENT, 7), Some(Life::Suspend));
        assert_eq!(l.on(SDL_WINDOWEVENT, 9), Some(Life::Resume));
    }
}
