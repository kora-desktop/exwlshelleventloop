//! A bar whose menu opens a second popup beside it, as a menu's own list does. After a
//! second each the menu comes, then its list; closing the menu then takes both.
//! Ends with an error when either popup never drew, or when the compositor objects.

use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use layershellev::reexport::*;
use layershellev::*;

const BAR: u32 = 0xFF40_4040;
const MENU: u32 = 0xFFFF_D000;
const LIST: u32 = 0xFF00_B0FF;

fn main() {
    let ev: WindowState<()> = WindowState::new("popup-from-popup")
        .with_size((0, 60))
        .with_layer(Layer::Top)
        .with_anchor(Anchor::Bottom | Anchor::Left | Anchor::Right)
        .with_exclusive_zone(60)
        .build()
        .unwrap();

    let (menu, list) = (id::Id::unique(), id::Id::unique());
    let (mut bar, mut drawn, mut step) = (None, Vec::new(), 0);
    let start = Instant::now();
    // The loop only wakes for events, so a tick moves the steps on.
    let (tick, ticks) = calloop::channel::channel();
    std::thread::spawn(move || {
        while tick.send(()).is_ok() {
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    ev.running_with_proxy(ticks, move |event, ev, index| match event {
        LayerShellEvent::RequestBuffer(file, shm, qh, width, height) => {
            let colour = match index {
                Some(id) if id == menu => MENU,
                Some(id) if id == list => LIST,
                _ => {
                    bar = index;
                    BAR
                }
            };
            drawn.extend(index);
            fill(file, (width, height), colour);
            let pool = shm.create_pool(file.as_fd(), (width * height * 4) as i32, qh, ());
            ReturnData::WlBuffer(pool.create_buffer(
                0,
                width as i32,
                height as i32,
                (width * 4) as i32,
                wl_shm::Format::Argb8888,
                qh,
                (),
            ))
        }
        LayerShellEvent::NormalDispatch => {
            let due = start.elapsed() > Duration::from_secs(step + 1);
            let Some(bar) = bar.filter(|_| due) else {
                return ReturnData::None;
            };
            step += 1;
            match step {
                1 => ev.append_return_data(popup(menu, bar, (200, 160), (40, 0, 1, 1), (1, 1))),
                2 => ev.append_return_data(popup(list, menu, (160, 80), (0, 90, 200, 30), (7, 8))),
                4 => {
                    for (name, id) in [("menu", menu), ("list", list)] {
                        let shown = drawn.contains(&id);
                        println!("{name}: {}", if shown { "drawn" } else { "NEVER DRAWN" });
                    }
                    ev.request_close(menu);
                }
                6 => {
                    println!("closed");
                    let all = drawn.contains(&menu) && drawn.contains(&list);
                    std::process::exit(i32::from(!all));
                }
                _ => {}
            }
            ReturnData::None
        }
        _ => ReturnData::None,
    })
    .unwrap();
}

/// A popup `id` over `parent`, placed by an anchor rectangle, its anchor and its gravity.
fn popup(
    id: id::Id,
    parent: id::Id,
    size: (u32, u32),
    (x, y, width, height): (i32, i32, i32, i32),
    (anchor, gravity): (u32, u32),
) -> ReturnData<()> {
    ReturnData::NewPopUp((
        NewPopUpSettings {
            size,
            position: (x, y),
            id: parent,
            blur: false,
            shadow: false,
            corner_radius: None,
            auto_size: false,
            anchor_rect_size: Some((width, height)),
            anchor,
            gravity,
            constraint_adjustment: 0,
            offset: None,
            reactive: false,
            grab: false,
            input_passthrough: false,
            tooltip_offset: None,
            tooltip_anchor: None,
            tooltip_delay_ms: None,
            capture_excluded: false,
        },
        id,
        None,
    ))
}

fn fill(file: &mut File, (width, height): (u32, u32), colour: u32) {
    let mut out = std::io::BufWriter::new(file);
    for _ in 0..width * height {
        out.write_all(&colour.to_ne_bytes()).unwrap();
    }
    out.flush().unwrap();
}
