//! Interactive design only. No library, GitHub, network, or installation access.
use gilrs::{Button, EventType, Gilrs};
use slint::{ComponentHandle, Timer, TimerMode};
use std::time::Duration;

slint::slint! {
    #[edition = "1.19"]
    import { UpdatePreview } from "preview.slint";
    export { UpdatePreview }
}

fn main() -> Result<(), slint::PlatformError> {
    let preview = UpdatePreview::new()?;
    preview.on_exit_preview(|| {
        let _ = slint::quit_event_loop();
    });
    let timer = Timer::default();
    if let Ok(mut pad) = Gilrs::new() {
        let weak = preview.as_weak();
        timer.start(TimerMode::Repeated, Duration::from_millis(30), move || {
            let Some(window) = weak.upgrade() else { return };
            while let Some(event) = pad.next_event() {
                if let EventType::ButtonPressed(button, _) = event.event {
                    window.invoke_navigate(
                        match button {
                            Button::DPadDown => "down",
                            Button::DPadUp => "up",
                            Button::South => "select",
                            Button::East => "back",
                            Button::North => "reset",
                            Button::West => "playback",
                            _ => continue,
                        }
                        .into(),
                    );
                }
            }
        });
    }
    preview.run()
}
