// SPDX-License-Identifier: GPL-3.0-or-later

//! Cover rendering, including animated WebP/APNG grids.
//!
//! GTK 4 cannot display `PixbufAnimation` directly, so frames are converted
//! to `gdk::Texture` and advanced with a timeout. The timer holds only a weak
//! reference to the picture, which makes it stop when a tile is destroyed.
//!
//! Every frame is scaled to the tile size before it becomes a texture. This
//! keeps the picture's *natural* size small as well: otherwise a 600x900 cover
//! would make the FlowBox lay out a single huge column and stretch the card.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::gdk::Texture;
use gtk::gdk_pixbuf::prelude::*;
use gtk::gdk_pixbuf::{InterpType, Pixbuf, PixbufAnimation, PixbufAnimationIter};

const MIN_DELAY: Duration = Duration::from_millis(20);
const COVER_WIDTH: i32 = 180;
const COVER_HEIGHT: i32 = 270;

/// Displays a cover. `generation` invalidates a previous animation loop when
/// the same picture is reused for another cover.
pub fn apply(picture: &gtk::Picture, path: &Path, animated: bool, generation: &Rc<Cell<u64>>) {
    let my_generation = generation.get() + 1;
    generation.set(my_generation);

    if !animated {
        // GTK loads files asynchronously in its own thread: no main-loop stall.
        picture.set_file(Some(&gtk::gio::File::for_path(path)));
        return;
    }

    let Ok(animation) = PixbufAnimation::from_file(path) else {
        picture.set_paintable(None::<&Texture>);
        return;
    };
    if animation.is_static_image() {
        if let Ok(texture) = cover_texture(path) {
            picture.set_paintable(Some(&texture));
        }
        return;
    }

    let iter = animation.iter(Some(SystemTime::now()));
    show_frame(picture, &iter);
    let first_delay = frame_delay(&iter);
    schedule(
        picture.downgrade(),
        iter,
        generation.clone(),
        my_generation,
        first_delay,
    );
}

#[allow(deprecated)]
fn cover_texture(path: &Path) -> Result<Texture, String> {
    // Decode straight to the tile size: full-size covers can be tens of MB.
    let scaled = Pixbuf::from_file_at_scale(path, COVER_WIDTH, COVER_HEIGHT, true)
        .map_err(|error| error.to_string())?;
    Ok(Texture::for_pixbuf(&scaled))
}

fn frame_delay(iter: &PixbufAnimationIter) -> Duration {
    iter.delay_time()
        .unwrap_or(Duration::from_millis(100))
        .max(MIN_DELAY)
}

#[allow(deprecated)]
fn show_frame(picture: &gtk::Picture, iter: &PixbufAnimationIter) {
    let pixbuf = iter.pixbuf();
    let scaled = pixbuf
        .scale_simple(COVER_WIDTH, COVER_HEIGHT, InterpType::Bilinear)
        .unwrap_or(pixbuf);
    picture.set_paintable(Some(&Texture::for_pixbuf(&scaled)));
}

fn schedule(
    picture: glib::WeakRef<gtk::Picture>,
    iter: PixbufAnimationIter,
    generation: Rc<Cell<u64>>,
    my_generation: u64,
    delay: Duration,
) {
    glib::timeout_add_local_once(delay, move || {
        if generation.get() != my_generation {
            return;
        }
        let Some(picture) = picture.upgrade() else {
            return;
        };
        iter.advance(SystemTime::now());
        show_frame(&picture, &iter);
        let next_delay = frame_delay(&iter);
        schedule(
            picture.downgrade(),
            iter,
            generation,
            my_generation,
            next_delay,
        );
    });
}

/// Paints a cover whose first frame was decoded and encoded to PNG in a
/// worker thread. Creating the texture on the main thread is then trivial.
pub fn apply_decoded(picture: &gtk::Picture, png: &[u8], generation: &Rc<Cell<u64>>) {
    let my_generation = generation.get() + 1;
    generation.set(my_generation);
    let bytes = glib::Bytes::from_owned(png.to_vec());
    match Texture::from_bytes(&bytes) {
        Ok(texture) => picture.set_paintable(Some(&texture)),
        Err(error) => tracing::warn!("could not create cover texture: {error}"),
    }
}
