mod app;
mod input;
mod ui;
mod view;
mod view_dock;

use std::path::{Path, PathBuf};

use gpui::{prelude::*, px, size, App, Bounds, WindowBounds, WindowOptions};
use gpui_platform::application;

use app::Sharedboard;

fn main() {
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap());
    let root = root.canonicalize().unwrap_or(root);
    // Drop Windows' verbatim prefix so paths display normally.
    let root = match root.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(stripped) => PathBuf::from(stripped),
        None => root,
    };
    // `sharedboard <file>` opens that file inside its parent folder.
    let (root, initial) = if root.is_file() {
        (
            root.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.clone()),
            Some(root),
        )
    } else {
        (root, None)
    };

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| Sharedboard::new(root, cx));
                if let Some(f) = initial {
                    view.update(cx, |this, _| {
                        this.open_path(f, window);
                    });
                }
                let focus = view.read(cx).focus.clone();
                window.focus(&focus, cx);
                // Ask before closing with unsaved changes.
                let guard = view.clone();
                window.on_window_should_close(cx, move |window, cx| {
                    guard.update(cx, |this, cx| {
                        let ok = this.request_close(window);
                        cx.notify();
                        ok
                    })
                });
                view
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
