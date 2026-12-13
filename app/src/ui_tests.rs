//! The music screen driven with the pointer, on Slint's testing backend: hover must not
//! make buttons blink, and dragging albums and queued tracks must reach the queue.

use std::cell::RefCell;
use std::rc::Rc;

use i_slint_backend_testing::ElementHandle;
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, ModelRc, VecModel};

use crate::{AlbumItem, AppWindow, Music, QueueItem};

fn find(ui: &AppWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
}

fn centre(e: &ElementHandle) -> LogicalPosition {
    let p = e.absolute_position();
    let s = e.size();
    LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
}

fn hover(ui: &AppWindow, at: LogicalPosition) {
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position: at });
}

fn queue_item(title: &str) -> QueueItem {
    QueueItem {
        title: title.into(),
        artist: "Artiste".into(),
        duration: "3:00".into(),
        current: false,
    }
}

#[test]
fn music_screen_hover_and_drag_and_drop() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    // The labels below are the French ones, whatever the machine's language.
    crate::i18n::select("fr");
    ui.window().set_size(slint::LogicalSize::new(1280.0, 860.0));
    ui.set_page(2);
    let music = ui.global::<Music>();
    music.set_no_folder(false);
    music.set_albums(ModelRc::new(VecModel::from(vec![AlbumItem {
        title: "Alpha".into(),
        artist: "Artiste".into(),
        ..Default::default()
    }])));
    music.set_queue(ModelRc::new(VecModel::from(vec![
        queue_item("Un"),
        queue_item("Deux"),
    ])));
    music.on_payload(|name| name.into());
    let drops = Rc::new(RefCell::new(Vec::new()));
    music.on_drop({
        let drops = drops.clone();
        move |what, at| drops.borrow_mut().push((what.to_string(), at))
    });
    ui.show().unwrap();

    // Hover: the card shows its two buttons, and they stay while the pointer is on them.
    let card = find(&ui, "Alpha, Artiste");
    let play = find(&ui, "Lire Alpha");
    let add = find(&ui, "Ajouter Alpha à la file");
    assert_eq!(play.computed_opacity(), 0.0);
    hover(&ui, centre(&card));
    assert_eq!(play.computed_opacity(), 1.0);
    assert_eq!(add.computed_opacity(), 1.0);
    for target in [centre(&play), centre(&add), centre(&play)] {
        hover(&ui, target);
        assert_eq!(
            play.computed_opacity(),
            1.0,
            "the buttons stay on their own hover"
        );
        assert_eq!(add.computed_opacity(), 1.0);
    }
    hover(&ui, LogicalPosition::new(5.0, 5.0));
    assert_eq!(play.computed_opacity(), 0.0);

    // Dragging the album to the bottom half of the first queued row: before row 1.
    let first = find(&ui, "Lire Un");
    let row = centre(&first);
    let below_middle = LogicalPosition::new(row.x, row.y + 10.0);
    card.mock_drag(below_middle, PointerEventButton::Left);
    assert_eq!(drops.borrow().last(), Some(&("album:0".to_string(), 1)));
    assert_eq!(music.get_drag(), "", "the drag is over");

    // Dragging the first queued track under the second one: to the end.
    let second = centre(&find(&ui, "Lire Deux"));
    first.mock_drag(
        LogicalPosition::new(second.x, second.y + 15.0),
        PointerEventButton::Left,
    );
    assert_eq!(drops.borrow().last(), Some(&("queue:0".to_string(), 2)));
}
