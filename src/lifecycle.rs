//! Lifecycle events from the platform: the app going to the background, a window being hidden or
//! resized, memory running low. Apps listen with [`crate::Window::on_lifecycle_event`].

use aurea_foundation::Occlusion;
use std::collections::HashMap;
use std::os::raw::c_void;
use std::sync::PoisonError;
use std::sync::{Arc, LazyLock, Mutex};

/// What the platform reports about the app or a window.
///
/// The `Application*` events come from the app as a whole and reach every window's listeners.
/// The others are about one window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LifecycleEvent {
    /// Application entered background (iOS: `applicationDidEnterBackground`).
    ApplicationDidEnterBackground,
    /// Application will enter foreground (iOS: `applicationWillEnterForeground`).
    ApplicationWillEnterForeground,
    /// Application paused (Android: `onPause`).
    ApplicationPaused,
    /// Application resumed (Android: `onResume`).
    ApplicationResumed,
    /// Application destroyed (Android: `onDestroy`).
    ApplicationDestroyed,
    /// Window will close.
    WindowWillClose,
    /// Window minimized.
    WindowMinimized,
    /// Window restored from minimized state.
    WindowRestored,
    /// Window moved.
    WindowMoved,
    /// Window resized.
    WindowResized,
    /// Memory warning received (iOS: `didReceiveMemoryWarning`).
    MemoryWarning,
    /// Surface lost (mobile: OpenGL/Vulkan context lost).
    SurfaceLost,
    /// Surface recreated (mobile: OpenGL/Vulkan context recreated).
    SurfaceRecreated,
    /// Other windows cover more or less of the window.
    Occlusion(Occlusion),
}

/// Callback function type for lifecycle events.
pub type LifecycleCallback = Arc<dyn Fn(LifecycleEvent) + Send + Sync>;

#[derive(Default)]
struct WindowLifecycle {
    internal: Option<LifecycleCallback>,
    subscribers: Vec<LifecycleCallback>,
}

impl WindowLifecycle {
    fn listeners(&self) -> Vec<LifecycleCallback> {
        self.internal
            .iter()
            .chain(self.subscribers.iter())
            .cloned()
            .collect()
    }
}

static LIFECYCLE_CALLBACKS: LazyLock<Mutex<HashMap<usize, WindowLifecycle>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Sets the bridge that runs first for a window, replacing the one before. Aurea uses it for its
/// own work; apps use [`crate::Window::on_lifecycle_event`].
pub fn register_lifecycle_callback(window: *mut c_void, callback: LifecycleCallback) {
    // dropped after the lock: a listener's drop may reach back into lifecycle
    let replaced = LIFECYCLE_CALLBACKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(window as usize)
        .or_default()
        .internal
        .replace(callback);
    drop(replaced);
}

/// Adds a listener for a window's lifecycle events. Listeners run in the order added, after the
/// bridge.
pub fn subscribe_lifecycle_callback(window: *mut c_void, callback: LifecycleCallback) {
    let mut callbacks = LIFECYCLE_CALLBACKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    callbacks
        .entry(window as usize)
        .or_default()
        .subscribers
        .push(callback);
}

/// Removes a window's bridge and all its listeners.
pub fn unregister_lifecycle_callback(window: *mut c_void) {
    // dropped after the lock: a listener's drop may reach back into lifecycle
    let removed = LIFECYCLE_CALLBACKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&(window as usize));
    drop(removed);
}

/// Runs a window's bridge and listeners for `event`.
pub fn invoke_lifecycle_callback(window: *mut c_void, event: LifecycleEvent) {
    let listeners = LIFECYCLE_CALLBACKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(window as usize))
        .map(WindowLifecycle::listeners)
        .unwrap_or_default();
    for listener in listeners {
        listener(event);
    }
}

/// Runs `event` for every window's bridge and listeners.
pub fn invoke_global_lifecycle_callback(event: LifecycleEvent) {
    let listeners: Vec<LifecycleCallback> = LIFECYCLE_CALLBACKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .flat_map(WindowLifecycle::listeners)
        .collect();
    for listener in listeners {
        listener(event);
    }
}

/// Maps an id from the native host to a [`LifecycleEvent`]; `None` for an unknown id. Ids 13 to 15
/// are [`LifecycleEvent::Occlusion`], counting from 13.
pub fn event_from_id(event_id: u32) -> Option<LifecycleEvent> {
    let event = match event_id {
        0 => LifecycleEvent::ApplicationDidEnterBackground,
        1 => LifecycleEvent::ApplicationWillEnterForeground,
        2 => LifecycleEvent::ApplicationPaused,
        3 => LifecycleEvent::ApplicationResumed,
        4 => LifecycleEvent::ApplicationDestroyed,
        5 => LifecycleEvent::WindowWillClose,
        6 => LifecycleEvent::WindowMinimized,
        7 => LifecycleEvent::WindowRestored,
        8 => LifecycleEvent::MemoryWarning,
        9 => LifecycleEvent::SurfaceLost,
        10 => LifecycleEvent::SurfaceRecreated,
        11 => LifecycleEvent::WindowMoved,
        12 => LifecycleEvent::WindowResized,
        13..=15 => LifecycleEvent::Occlusion(Occlusion::from_raw(
            i32::try_from(event_id - 13).unwrap_or(0),
        )),
        _ => return None,
    };
    Some(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    #[test]
    fn subscribing_does_not_displace_the_internal_bridge() {
        let window = 0x1001 as *mut c_void;
        let bridge = Arc::new(AtomicU32::new(0));
        let listener = Arc::new(AtomicU32::new(0));

        let b = Arc::clone(&bridge);
        register_lifecycle_callback(
            window,
            Arc::new(move |_| {
                b.fetch_add(1, Ordering::Relaxed);
            }),
        );
        let l = Arc::clone(&listener);
        subscribe_lifecycle_callback(
            window,
            Arc::new(move |_| {
                l.fetch_add(1, Ordering::Relaxed);
            }),
        );

        invoke_lifecycle_callback(window, LifecycleEvent::WindowWillClose);

        assert_eq!(bridge.load(Ordering::Relaxed), 1, "the bridge still runs");
        assert_eq!(
            listener.load(Ordering::Relaxed),
            1,
            "and so does the listener"
        );
        unregister_lifecycle_callback(window);
    }

    /// Notes whether the registry lock is free when the listener holding it is dropped.
    struct DropProbe(Arc<AtomicBool>);

    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0
                .store(LIFECYCLE_CALLBACKS.try_lock().is_ok(), Ordering::SeqCst);
        }
    }

    #[test]
    fn listeners_drop_after_the_registry_lock_is_released() {
        let window = 0x1005 as *mut c_void;
        let free = Arc::new(AtomicBool::new(false));
        let probe = DropProbe(Arc::clone(&free));
        subscribe_lifecycle_callback(
            window,
            Arc::new(move |_| {
                let _ = &probe;
            }),
        );
        unregister_lifecycle_callback(window);
        assert!(
            free.load(Ordering::SeqCst),
            "dropped under the lock on unregister"
        );

        let probe = DropProbe(Arc::clone(&free));
        free.store(false, Ordering::SeqCst);
        register_lifecycle_callback(
            window,
            Arc::new(move |_| {
                let _ = &probe;
            }),
        );
        register_lifecycle_callback(window, Arc::new(|_| {}));
        assert!(
            free.load(Ordering::SeqCst),
            "dropped under the lock on replace"
        );
        unregister_lifecycle_callback(window);
    }

    #[test]
    fn every_subscriber_is_called_in_order() {
        let window = 0x1002 as *mut c_void;
        let order = Arc::new(Mutex::new(Vec::new()));

        for tag in 1..=3u32 {
            let seen = Arc::clone(&order);
            subscribe_lifecycle_callback(
                window,
                Arc::new(move |_| {
                    seen.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(tag);
                }),
            );
        }

        invoke_lifecycle_callback(window, LifecycleEvent::WindowRestored);

        assert_eq!(
            *order.lock().unwrap_or_else(PoisonError::into_inner),
            vec![1, 2, 3]
        );
        unregister_lifecycle_callback(window);
    }

    #[test]
    fn unregistering_clears_every_listener() {
        let window = 0x1003 as *mut c_void;
        let calls = Arc::new(AtomicU32::new(0));
        let c = Arc::clone(&calls);
        subscribe_lifecycle_callback(
            window,
            Arc::new(move |_| {
                c.fetch_add(1, Ordering::Relaxed);
            }),
        );

        unregister_lifecycle_callback(window);
        invoke_lifecycle_callback(window, LifecycleEvent::WindowRestored);

        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn lifecycle_event_ids_map_to_events() {
        assert_eq!(
            event_from_id(0),
            Some(LifecycleEvent::ApplicationDidEnterBackground)
        );
        assert_eq!(
            event_from_id(1),
            Some(LifecycleEvent::ApplicationWillEnterForeground)
        );
        assert_eq!(event_from_id(2), Some(LifecycleEvent::ApplicationPaused));
        assert_eq!(event_from_id(3), Some(LifecycleEvent::ApplicationResumed));
        assert_eq!(event_from_id(4), Some(LifecycleEvent::ApplicationDestroyed));
        assert_eq!(event_from_id(9), Some(LifecycleEvent::SurfaceLost));
        assert_eq!(event_from_id(10), Some(LifecycleEvent::SurfaceRecreated));
        assert_eq!(event_from_id(99), None);
    }

    #[test]
    fn lifecycle_callback_invoked_on_pause_resume_surface_lost() {
        let received = Arc::new(AtomicU32::new(0));
        let r = received.clone();
        register_lifecycle_callback(
            0x1000 as *mut c_void,
            Arc::new(move |e| {
                let id = match e {
                    LifecycleEvent::ApplicationPaused => 2,
                    LifecycleEvent::ApplicationResumed => 3,
                    LifecycleEvent::SurfaceLost => 9,
                    LifecycleEvent::SurfaceRecreated => 10,
                    _ => 0,
                };
                r.store(id, Ordering::SeqCst);
            }),
        );

        invoke_lifecycle_callback(0x1000 as *mut c_void, LifecycleEvent::ApplicationPaused);
        assert_eq!(received.load(Ordering::SeqCst), 2);

        invoke_lifecycle_callback(0x1000 as *mut c_void, LifecycleEvent::ApplicationResumed);
        assert_eq!(received.load(Ordering::SeqCst), 3);

        invoke_lifecycle_callback(0x1000 as *mut c_void, LifecycleEvent::SurfaceLost);
        assert_eq!(received.load(Ordering::SeqCst), 9);

        invoke_lifecycle_callback(0x1000 as *mut c_void, LifecycleEvent::SurfaceRecreated);
        assert_eq!(received.load(Ordering::SeqCst), 10);

        unregister_lifecycle_callback(0x1000 as *mut c_void);
        invoke_lifecycle_callback(0x1000 as *mut c_void, LifecycleEvent::ApplicationPaused);
        assert_eq!(received.load(Ordering::SeqCst), 10);
    }
}
