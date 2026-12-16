//! Applications choose mouse tracking and encoding via the terminal's VT
//! modes. Shift retains local scrollback and text selection.
use super::*;
use gpui::Modifiers;
use vt100::{MouseProtocolEncoding as Encoding, MouseProtocolMode as Mode};

#[derive(Clone, Copy)]
pub(super) enum Pointer {
    Press(MouseButton),
    Release(MouseButton),
    Move(Option<MouseButton>),
    Wheel(isize),
}

#[derive(Default)]
pub(super) struct Tracking {
    pressed: Option<MouseButton>,
    last: Option<(u16, u16)>,
}

fn button_code(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::Navigate(_) => None,
    }
}

fn packet(
    mode: Mode,
    encoding: Encoding,
    event: Pointer,
    modifiers: Modifiers,
    (x, y): (u16, u16),
) -> Option<Vec<u8>> {
    if mode == Mode::None || x == 0 || y == 0 {
        return None;
    }
    let mut code = match event {
        Pointer::Press(button) => button_code(button)?,
        _ if mode == Mode::Press => return None,
        Pointer::Release(button) if encoding == Encoding::Sgr => button_code(button)?,
        Pointer::Release(_) => 3,
        Pointer::Move(button)
            if mode == Mode::AnyMotion || (mode == Mode::ButtonMotion && button.is_some()) =>
        {
            32 + button.and_then(button_code).unwrap_or(3)
        }
        Pointer::Move(_) => return None,
        Pointer::Wheel(0) => return None,
        Pointer::Wheel(n) => 64 + u8::from(n < 0),
    };
    if mode != Mode::Press {
        code += 4 * u8::from(modifiers.shift)
            + 8 * u8::from(modifiers.alt)
            + 16 * u8::from(modifiers.control);
    }
    let bytes = match encoding {
        Encoding::Sgr => {
            let mark = if matches!(event, Pointer::Release(_)) {
                'm'
            } else {
                'M'
            };
            format!("\x1b[<{code};{x};{y}{mark}").into_bytes()
        }
        Encoding::Utf8 => {
            let mut data = String::from("\x1b[M");
            for n in [u16::from(code), x, y] {
                data.push(char::from_u32(u32::from(n) + 32)?);
            }
            data.into_bytes()
        }
        Encoding::Default => {
            if x > 223 || y > 223 {
                return None;
            }
            vec![27, b'[', b'M', code + 32, x as u8 + 32, y as u8 + 32]
        }
    };
    let repeats = if let Pointer::Wheel(n) = event {
        n.unsigned_abs().min(32)
    } else {
        1
    };
    Some(bytes.repeat(repeats))
}

impl Desktop {
    pub(super) fn forward_mouse(
        &mut self,
        pane: Pane,
        event: Pointer,
        position: Point<Pixels>,
        modifiers: Modifiers,
    ) -> bool {
        if !self.drives_pane(pane) {
            return false;
        }
        let view = self.pty_mut(pane);
        let screen = view.parser.screen();
        let mode = screen.mouse_protocol_mode();
        let release = matches!(event, Pointer::Release(_));
        if let Pointer::Release(button) = event
            && view.tracking.pressed.take() != Some(button)
        {
            return false;
        }
        if mode == Mode::None
            || view.slot.is_none()
            || view.exited
            || screen.scrollback() > 0
            || (!release && (modifiers.shift || modifiers.platform))
        {
            return false;
        }
        let geometry = view.geometry.get();
        let cols = usize::from(screen.size().1);
        let index = geometry.index(position, screen.size());
        let cell = ((index % cols) as u16 + 1, (index / cols) as u16 + 1);
        let tracking = &mut view.tracking;
        match event {
            Pointer::Press(button) => tracking.pressed = Some(button),
            Pointer::Move(held) => {
                if tracking.last == Some(cell)
                    || !geometry.bounds.contains(&position)
                    || held != tracking.pressed
                    || view.dragging
                {
                    return true;
                }
            }
            Pointer::Wheel(_) if mode == Mode::Press => return false,
            _ => {}
        }
        tracking.last = Some(cell);
        if let Some(data) = packet(
            mode,
            screen.mouse_protocol_encoding(),
            event,
            modifiers,
            cell,
        ) {
            self.send_terminal(pane, &data);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MouseButton::*;
    #[test]
    fn sgr_reports_one_based_cells_motion_modifiers_and_wheel_events() {
        let press = Pointer::Press(Left);
        let release = Pointer::Release(Left);
        let drag = Pointer::Move(Some(Left));
        let hover = Pointer::Move(None);
        let send = |mode, event| packet(mode, Encoding::Sgr, event, Modifiers::default(), (12, 5));
        assert!(send(Mode::None, press).is_none());
        assert_eq!(send(Mode::Press, press).unwrap(), b"\x1b[<0;12;5M");
        assert!(send(Mode::Press, release).is_none());
        assert_eq!(send(Mode::PressRelease, release).unwrap(), b"\x1b[<0;12;5m");
        assert!(send(Mode::PressRelease, drag).is_none());
        assert_eq!(send(Mode::ButtonMotion, drag).unwrap(), b"\x1b[<32;12;5M");
        assert!(send(Mode::ButtonMotion, hover).is_none());
        assert_eq!(send(Mode::AnyMotion, hover).unwrap(), b"\x1b[<35;12;5M");
        assert_eq!(
            send(Mode::ButtonMotion, Pointer::Wheel(2)).unwrap(),
            b"\x1b[<64;12;5M\x1b[<64;12;5M"
        );
        assert_eq!(
            send(Mode::PressRelease, Pointer::Wheel(-1)).unwrap(),
            b"\x1b[<65;12;5M"
        );
        let modified = Modifiers {
            control: true,
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            packet(
                Mode::PressRelease,
                Encoding::Sgr,
                Pointer::Press(Right),
                modified,
                (425, 17)
            )
            .unwrap(),
            b"\x1b[<26;425;17M"
        );
    }

    #[test]
    fn classic_and_utf8_encodings_never_wrap_large_columns() {
        let send = |encoding, x| {
            packet(
                Mode::PressRelease,
                encoding,
                Pointer::Release(Middle),
                Default::default(),
                (x, 2),
            )
        };
        assert_eq!(
            send(Encoding::Default, 3).unwrap(),
            [27, 91, 77, 35, 35, 34]
        );
        assert_eq!(send(Encoding::Default, 223).unwrap()[4], 255);
        assert!(send(Encoding::Default, 224).is_none());
        assert!(send(Encoding::Sgr, 0).is_none());
        assert_eq!(
            String::from_utf8(send(Encoding::Utf8, 224).unwrap()).unwrap(),
            "\x1b[M#\u{100}\""
        );
    }
}
