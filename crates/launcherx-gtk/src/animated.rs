// SPDX-License-Identifier: GPL-3.0-or-later

//! Cover rendering, including animated WebP/APNG grids.
//!
//! GTK 4 cannot display `PixbufAnimation` directly, so frames are converted
//! to `gdk::Texture` and advanced with a timeout. The timer holds only a weak
//! reference to the image, which makes it stop when a tile is destroyed.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::gdk::Texture;
use gtk::gdk_pixbuf::prelude::*;
use gtk::gdk_pixbuf::{PixbufAnimation, PixbufAnimationIter};

const MIN_DELAY: Duration = Duration::from_millis(20);

/// Displays a cover. `generation` invalidates a previous animation loop when
/// the same image is reused for another cover.
pub fn apply(image: &gtk::Image, path: &Path, animated: bool, generation: &Rc<Cell<u64>>) {
    let my_generation = generation.get() + 1;
    generation.set(my_generation);

    if !animated {
        match Texture::from_filename(path) {
            Ok(texture) => image.set_paintable(Some(&texture)),
            Err(error) => {
                tracing::warn!("could not load cover {}: {error}", path.display());
                image.set_icon_name(Some("applications-games-symbolic"));
            }
        }
        return;
    }

    let Ok(animation) = PixbufAnimation::from_file(path) else {
        image.set_icon_name(Some("applications-games-symbolic"));
        return;
    };
    if animation.is_static_image() {
        if let Ok(texture) = Texture::from_filename(path) {
            image.set_paintable(Some(&texture));
        }
        return;
    }

    let iter = animation.iter(Some(SystemTime::now()));
    show_frame(image, &iter);
    let first_delay = frame_delay(&iter);
    schedule(
        image.downgrade(),
        iter,
        generation.clone(),
        my_generation,
        first_delay,
    );
}

fn frame_delay(iter: &PixbufAnimationIter) -> Duration {
    iter.delay_time()
        .unwrap_or(Duration::from_millis(100))
        .max(MIN_DELAY)
}

#[allow(deprecated)]
fn show_frame(image: &gtk::Image, iter: &PixbufAnimationIter) {
    image.set_paintable(Some(&Texture::for_pixbuf(&iter.pixbuf())));
}

fn schedule(
    image: glib::WeakRef<gtk::Image>,
    iter: PixbufAnimationIter,
    generation: Rc<Cell<u64>>,
    my_generation: u64,
    delay: Duration,
) {
    glib::timeout_add_local_once(delay, move || {
        if generation.get() != my_generation {
            return;
        }
        let Some(image) = image.upgrade() else {
            return;
        };
        iter.advance(SystemTime::now());
        show_frame(&image, &iter);
        let next_delay = frame_delay(&iter);
        schedule(
            image.downgrade(),
            iter,
            generation,
            my_generation,
            next_delay,
        );
    });
}
