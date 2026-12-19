use lowk_types::CursorSource;

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemCursor;

impl CursorSource for SystemCursor {
    fn position(&self) -> (f64, f64) {
        crate::platform::cursor_position()
    }
}
