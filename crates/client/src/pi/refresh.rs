//! Temporary client refresh limit. Use the compositor's mode objects so
//! the Pi updater needs no extra utilities, custom timings or desktop files.
use anyhow::{ensure, Result};
use wayland_client::{
    delegate_noop, event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::wl_registry,
    Connection, Dispatch, EventQueue, QueueHandle,
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1 as ConfigHead,
    zwlr_output_configuration_v1::{self as config, ZwlrOutputConfigurationV1 as Config},
    zwlr_output_head_v1::{self as head, ZwlrOutputHeadV1 as Head},
    zwlr_output_manager_v1::{self as manager, ZwlrOutputManagerV1 as Manager},
    zwlr_output_mode_v1::{self as mode, ZwlrOutputModeV1 as Mode},
};

#[derive(Default, Copy, Clone)]
struct Timing {
    size: (i32, i32),
    millihz: i32, // Wayland reports millihertz.
}

impl Timing {
    fn target<'a, T>(&self, modes: &'a [(T, Timing)]) -> Option<&'a T> {
        if self.millihz <= 60_000 || self.size.0 <= 0 || self.size.1 <= 0 {
            return None;
        }
        // Pair 119.88 with 59.94 and 120 with 60 when both are advertised.
        modes
            .iter()
            .filter(|(_, m)| m.size == self.size && (59_900..=60_000).contains(&m.millihz))
            .min_by_key(|(_, m)| self.millihz.abs_diff(2 * m.millihz))
            .map(|(mode, _)| mode)
    }
}

#[derive(Default)]
struct Output {
    head: Option<Head>,
    enabled: bool,
    invalid: bool,
    serial: Option<u32>,
    modes: Vec<(Mode, Timing)>,
    current: Option<Mode>,
    rejected: bool,
}

pub struct Limit {
    queue: EventQueue<Output>,
    manager: Manager,
    output: Output,
    original: Mode,
    temporary: Mode,
}

impl Limit {
    pub fn start() -> Option<Box<Self>> {
        Self::try_start().unwrap_or_else(|err| {
            eprintln!("App refresh limit unavailable: {err:#}");
            None
        })
    }

    fn try_start() -> Result<Option<Box<Self>>> {
        let connection = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<Output>(&connection)?;
        let manager = globals.bind::<Manager, _, _>(&queue.handle(), 1..=1, ())?;
        let mut output = Output::default();
        queue.roundtrip(&mut output)?;
        if output.invalid || !output.enabled || output.serial.is_none() {
            return Ok(None);
        }
        let Some((original, timing)) = output
            .modes
            .iter()
            .find(|(mode, _)| Some(mode) == output.current.as_ref())
        else {
            return Ok(None);
        };
        let Some(temporary) = timing.target(&output.modes) else {
            return Ok(None);
        };
        let mut limit = Box::new(Self {
            original: original.clone(),
            temporary: temporary.clone(),
            queue,
            manager,
            output,
        });
        limit.switch(false)?;
        Ok(Some(limit))
    }

    fn switch(&mut self, restore: bool) -> Result<()> {
        let output = &mut self.output;
        if restore {
            // Keep the same connection. A cable change or a manual mode
            // change while browsing or playing must not be undone on exit.
            self.queue.roundtrip(output)?;
        }
        let (from, to) = if restore {
            (&self.temporary, &self.original)
        } else {
            (&self.original, &self.temporary)
        };
        let (Some(head), Some(serial)) = (&output.head, output.serial) else {
            return Ok(());
        };
        if output.invalid
            || output.rejected
            || !output.enabled
            || output.current.as_ref() != Some(from)
        {
            return Ok(());
        }
        let Some((_, target)) = output.modes.iter().find(|(mode, _)| mode == to) else {
            return Ok(());
        };
        let rate = target.millihz;
        let handle = self.queue.handle();
        let request = self.manager.create_configuration(serial, &handle, ());
        request.enable_head(head, &handle, ()).set_mode(to);
        request.apply();
        self.queue.roundtrip(output)?;
        ensure!(!output.rejected, "Compositor rejected the refresh rate");
        eprintln!("App refresh requested {:.3} Hz", f64::from(rate) / 1000.);
        Ok(())
    }
}

impl Drop for Limit {
    fn drop(&mut self) {
        if let Err(err) = self.switch(true) {
            eprintln!("Could not restore desktop refresh rate: {err:#}");
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Output {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<Manager, ()> for Output {
    event_created_child!(Output, Manager, [manager::EVT_HEAD_OPCODE => (Head, ())]);

    fn event(
        s: &mut Self,
        _: &Manager,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            // A configuration must include every head. Never reconfigure
            // a multi-monitor desktop or guess which display mpv will use.
            manager::Event::Head { head } => s.invalid |= s.head.replace(head).is_some(),
            manager::Event::Done { serial } => s.serial = Some(serial),
            manager::Event::Finished => s.invalid = true,
            _ => (),
        }
    }
}

impl Dispatch<Head, ()> for Output {
    event_created_child!(Output, Head, [head::EVT_MODE_OPCODE => (Mode, ())]);

    fn event(
        s: &mut Self,
        _: &Head,
        event: head::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            head::Event::Mode { mode } => s.modes.push((mode, Timing::default())),
            head::Event::Enabled { enabled } => s.enabled = enabled != 0,
            head::Event::CurrentMode { mode } => s.current = Some(mode),
            head::Event::Finished => s.invalid = true,
            _ => (),
        }
    }
}

impl Dispatch<Mode, ()> for Output {
    fn event(
        s: &mut Self,
        mode: &Mode,
        event: mode::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some((_, timing)) = s.modes.iter_mut().find(|(m, _)| m == mode) else {
            return;
        };
        match event {
            mode::Event::Size { width, height } => timing.size = (width, height),
            mode::Event::Refresh { refresh } => timing.millihz = refresh,
            mode::Event::Finished => s.modes.retain(|(m, _)| m != mode),
            _ => (),
        }
    }
}

delegate_noop!(Output: ConfigHead);
impl Dispatch<Config, ()> for Output {
    fn event(
        s: &mut Self,
        request: &Config,
        event: config::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        s.rejected = !matches!(event, config::Event::Succeeded);
        request.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hd(millihz: i32) -> Timing {
        Timing {
            size: (1920, 1080),
            millihz,
        }
    }

    #[test]
    fn matches_advertised_modes_at_the_same_resolution() {
        let other = Timing {
            size: (3840, 2160),
            millihz: 60_000,
        };
        let modes = [(1, other), (2, hd(59_940)), (3, hd(60_000))];
        assert_eq!(hd(120_000).target(&modes), Some(&3));
        assert_eq!(hd(119_880).target(&modes), Some(&2));
        assert_eq!(hd(120_000).target(&modes[..2]), Some(&2));
        assert_eq!(hd(120_000).target(&modes[..1]), None);
        assert_eq!(hd(120_000).target(&[(1, hd(50_000))]), None);
        for millihz in [0, 24_000, 50_000, 59_940, 60_000] {
            assert_eq!(hd(millihz).target(&modes), None);
        }
    }
}
