//! WebKitGTK child views use GTK containers, so physical Tauri bounds do not position them.

use std::sync::atomic::Ordering;

use gtk::prelude::*;
use tauri::{Manager, Rect, Runtime, Webview, Window, webview::WebviewBuilder};

use super::{CHROME, CHROME_HEIGHT, SiteBrowser, WINDOW, visibility};

const SPLIT: &str = "piui-site-browser-split";
const DOCK: &str = "piui-site-browser-dock";

async fn on_main<R: Runtime, T: Send + 'static>(
    window: &Window<R>,
    action: impl FnOnce(&Window<R>) -> tauri::Result<T> + Send + 'static,
) -> tauri::Result<T> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let main = window.clone();
    window.run_on_main_thread(move || {
        let _ = send.send(action(&main));
    })?;
    receive.await.map_err(|_| tauri::Error::WebviewNotFound)?
}

fn on_native<R: Runtime>(
    view: &Webview<R>,
    action: impl FnOnce(webkit2gtk::WebView) -> tauri::Result<()> + Send + 'static,
) -> tauri::Result<()> {
    // Wry dispatches with_webview synchronously when on_main is already on the GTK thread.
    let (send, mut receive) = tokio::sync::oneshot::channel();
    view.with_webview(move |platform| {
        let _ = send.send(action(platform.inner()));
    })?;
    receive
        .try_recv()
        .map_err(|_| tauri::Error::WebviewNotFound)?
}

fn parent_box(view: &webkit2gtk::WebView) -> tauri::Result<gtk::Box> {
    view.parent()
        .and_downcast::<gtk::Box>()
        .ok_or(tauri::Error::WebviewNotFound)
}

fn child_box(parent: &gtk::Box, name: &str) -> tauri::Result<gtk::Box> {
    parent
        .children()
        .into_iter()
        .find(|child| child.widget_name() == name)
        .and_downcast::<gtk::Box>()
        .ok_or(tauri::Error::WebviewNotFound)
}

fn configure_native(workbench: &webkit2gtk::WebView) -> tauri::Result<()> {
    let outer = parent_box(workbench)?;
    if outer.widget_name() == SPLIT {
        return child_box(&outer, DOCK).map(|_| ());
    }
    let position = outer
        .children()
        .iter()
        .position(|child| child == workbench.upcast_ref::<gtk::Widget>())
        .ok_or(tauri::Error::WebviewNotFound)? as i32;
    let (expand, fill, padding, pack) = outer.query_child_packing(workbench);

    let split = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    split.set_widget_name(SPLIT);
    split.set_homogeneous(true);
    let dock = gtk::Box::new(gtk::Orientation::Vertical, 0);
    dock.set_widget_name(DOCK);
    dock.set_no_show_all(true);

    outer.remove(workbench);
    outer.pack_start(&split, expand, fill, padding);
    outer.set_child_packing(&split, expand, fill, padding, pack);
    outer.reorder_child(&split, position);
    split.pack_start(workbench, true, true, 0);
    split.pack_end(&dock, true, true, 0);
    split.show();
    Ok(())
}

pub(super) async fn add_child<R: Runtime>(
    window: &Window<R>,
    builder: WebviewBuilder<R>,
    bounds: Rect,
    toolbar: bool,
) -> tauri::Result<Webview<R>> {
    on_main(window, move |window| {
        if toolbar {
            let workbench = window
                .get_webview(WINDOW)
                .ok_or(tauri::Error::WebviewNotFound)?;
            on_native(&workbench, |workbench| configure_native(&workbench))?;
        }
        // Tauri adds children to the outer GtkBox first. Move the child
        // before returning to GTK's event loop, so it is never drawn there.
        let view = window.add_child(builder, bounds.position, bounds.size)?;
        if let Err(error) = on_native(&view, move |view| attach_native(&view, toolbar)) {
            let _ = view.close();
            return Err(error);
        }
        Ok(view)
    })
    .await
}

fn attach_native(view: &webkit2gtk::WebView, toolbar: bool) -> tauri::Result<()> {
    let outer = parent_box(view)?;
    let split = child_box(&outer, SPLIT)?;
    let dock = child_box(&split, DOCK)?;
    // Tao uses show_all when showing the main window. Only the selected tab
    // should be visible, even after restoring the window from the tray.
    view.set_no_show_all(true);
    view.hide();
    outer.remove(view);
    if toolbar {
        view.set_height_request(CHROME_HEIGHT as i32);
        dock.pack_start(view, false, false, 0);
    } else {
        dock.pack_end(view, true, true, 0);
    }
    Ok(())
}

pub(super) fn set_tab_visible<R: Runtime>(view: &Webview<R>, visible: bool) -> tauri::Result<()> {
    view.with_webview(move |platform| platform.inner().set_visible(visible))
}

pub(super) async fn set_open<R: Runtime>(
    window: &Window<R>,
    browser: &SiteBrowser,
    active: Option<u32>,
    open: bool,
) -> tauri::Result<()> {
    let chrome = window
        .get_webview(CHROME)
        .ok_or(tauri::Error::WebviewNotFound)?;
    let workbench = window
        .get_webview(WINDOW)
        .ok_or(tauri::Error::WebviewNotFound)?;
    let update = |open| async move {
        on_main(window, move |window| {
            let chrome = window
                .get_webview(CHROME)
                .ok_or(tauri::Error::WebviewNotFound)?;
            on_native(&chrome, move |toolbar| {
                let dock = parent_box(&toolbar)?;
                if dock.widget_name() != DOCK {
                    return Err(tauri::Error::WebviewNotFound);
                }
                toolbar.set_visible(open);
                dock.set_visible(open);
                Ok(())
            })?;
            // All GTK changes run in one main-loop turn.
            visibility(window, active.filter(|_| open))
        })
        .await
    };
    let was_open = browser.dock_open.swap(open, Ordering::AcqRel);
    let focus = |open| {
        let _ = if open {
            chrome.set_focus()
        } else {
            workbench.set_focus()
        };
    };
    if let Err(error) = update(open).await {
        browser.dock_open.store(was_open, Ordering::Release);
        let _ = update(was_open).await;
        focus(was_open);
        return Err(error);
    }
    focus(open);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a native GTK display, for example xvfb-run"]
    fn native_dock_shares_the_window_and_restores_workbench_width() {
        gtk::init().expect("GTK display");
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let workbench = webkit2gtk::WebView::new();
        let toolbar = webkit2gtk::WebView::new();
        let page = webkit2gtk::WebView::new();
        let background = webkit2gtk::WebView::new();
        window.add(&outer);
        outer.pack_start(&workbench, true, true, 0);
        window.show_all();
        configure_native(&workbench).expect("dock");
        configure_native(&workbench).expect("existing dock");
        outer.pack_start(&toolbar, true, true, 0);
        attach_native(&toolbar, true).expect("toolbar");
        outer.pack_start(&page, true, true, 0);
        attach_native(&page, false).expect("tab");
        outer.pack_start(&background, true, true, 0);
        attach_native(&background, false).expect("background tab");
        let dock = parent_box(&toolbar).expect("toolbar parent");
        assert_eq!(parent_box(&page).expect("tab parent"), dock);
        assert_eq!(outer.children().len(), 1);
        window.show_all();
        toolbar.show();
        dock.show();
        page.set_visible(true);
        assert!(!background.is_mapped());
        for width in [1000, 1400] {
            outer.size_allocate(&gtk::Allocation::new(0, 0, width, 720));
            assert_eq!(workbench.allocation().width(), width / 2);
            assert_eq!(toolbar.allocation().height(), CHROME_HEIGHT as i32);
            assert_eq!(page.allocation().x(), width / 2);
            assert_eq!(page.allocation().y(), CHROME_HEIGHT as i32);
            assert_eq!(page.allocation().height(), 720 - CHROME_HEIGHT as i32);
        }
        dock.hide();
        outer.size_allocate(&gtk::Allocation::new(0, 0, 1400, 720));
        assert_eq!(workbench.allocation().width(), 1400);
        assert!(!page.is_mapped());
        page.hide();
        window.hide();
        window.show_all();
        assert!(!dock.is_visible());
        dock.show();
        page.set_visible(true);
        assert!(page.is_mapped());
        assert!(!background.is_mapped());

        dock.remove(&toolbar);
        let replacement = webkit2gtk::WebView::new();
        outer.pack_start(&replacement, true, true, 0);
        configure_native(&workbench).expect("dock after toolbar closes");
        attach_native(&replacement, true).expect("replacement toolbar");
        assert_eq!(parent_box(&replacement).expect("replacement parent"), dock);
        assert!(page.is_mapped());
    }
}
