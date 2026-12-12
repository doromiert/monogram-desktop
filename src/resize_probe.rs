//! Native test helper. Observe a GTK paint, not just a changed size request.
use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub(crate) struct ResizeProbe {
    window: adw::ApplicationWindow,
    clock: gdk::FrameClock,
    handler: Option<glib::SignalHandlerId>,
    requested: Rc<Cell<Option<(i32, i32, Instant)>>>,
    count: Rc<Cell<usize>>,
    slowest: Rc<Cell<Duration>>,
}

impl ResizeProbe {
    pub fn new(window: &adw::ApplicationWindow) -> Self {
        assert!(window.is_resizable());
        let clock = window
            .frame_clock()
            .expect("map window before testing resizes");
        let requested = Rc::new(Cell::new(None::<(i32, i32, Instant)>));
        let count = Rc::new(Cell::new(0));
        let slowest = Rc::new(Cell::new(Duration::ZERO));
        let handler = clock.connect_after_paint({
            let window = window.clone();
            let requested = requested.clone();
            let count = count.clone();
            let slowest = slowest.clone();
            move |_| {
                let Some((w, h, start)) = requested.get() else {
                    return;
                };
                // Allow for the shadow around client-side window decorations.
                if (window.width() - w).abs() <= 40 && (window.height() - h).abs() <= 40 {
                    requested.set(None);
                    count.set(count.get() + 1);
                    slowest.set(slowest.get().max(start.elapsed()));
                }
            }
        });
        Self {
            window: window.clone(),
            clock,
            handler: Some(handler),
            requested,
            count,
            slowest,
        }
    }

    pub fn resize_to(&self, width: i32, height: i32) {
        assert!(
            self.requested.get().is_none(),
            "previous resize is still pending"
        );
        assert!((self.window.width() - width).abs() > 40);
        self.requested.set(Some((width, height, Instant::now())));
        self.window.set_default_size(width, height);
    }

    pub fn painted(&self) -> usize {
        self.count.get()
    }

    pub fn verify(&self, expected: usize) {
        eprintln!(
            "Painted {} resizes, slowest={:?}, final={}×{}",
            self.painted(),
            self.slowest.get(),
            self.window.width(),
            self.window.height()
        );
        assert_eq!(
            self.painted(),
            expected,
            "window did not repaint during loading"
        );
        assert!(self.slowest.get() < Duration::from_millis(400));
    }
}

impl Drop for ResizeProbe {
    fn drop(&mut self) {
        if let Some(handler) = self.handler.take() {
            self.clock.disconnect(handler);
        }
    }
}
