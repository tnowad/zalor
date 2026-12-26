//! The right-click menu of the `XEmbed` tray icon: its lines, their places and their picture.
//! One flat list (no submenus) with the important actions of the SNI menu: show or hide, the
//! unread chats, do not disturb, mute all and quit.

use zalor_ui::i18n::t;

use super::text::{self, Canvas};
use super::{DndChoice, TrayAction, TrayModel};

const BACKGROUND: u32 = 0x0026_282c;
const HOVER: u32 = 0x0000_52cc;
const TEXT: u32 = 0x00f2_f3f5;
const DIM: u32 = 0x008d_9199;
const LINE: u32 = 0x0045_484f;

/// Longer names are cut, so a long group name does not make the menu as wide as the screen.
const MAX_LABEL: usize = 44;

#[derive(Debug, PartialEq, Eq)]
pub enum Entry {
    Separator,
    Item {
        label: String,
        /// `None`: a heading, not to be picked.
        action: Option<TrayAction>,
        checked: bool,
    },
}

fn item(label: &str, action: Option<TrayAction>) -> Entry {
    let label = match label.char_indices().nth(MAX_LABEL) {
        Some((end, _)) => format!("{}\u{2026}", &label[..end]),
        None => label.to_owned(),
    };
    Entry::Item {
        label,
        action,
        checked: false,
    }
}

/// The lines of the menu. `dnd_until_ms` is the "do not disturb" setting, `now_ms` the time.
pub fn entries(model: &TrayModel, dnd_until_ms: i64, now_ms: i64) -> Vec<Entry> {
    let muted_all = dnd_until_ms == zalor_ui::mute::FOREVER;
    let timed = !muted_all && dnd_until_ms > now_ms;
    let mut out = vec![
        item(model.toggle_label(), Some(TrayAction::ToggleVisible)),
        item(&model.unread_label(), None),
    ];
    if model.signed_in {
        out.extend(model.top_unread.iter().map(|unread| {
            item(
                &TrayModel::unread_item_label(unread),
                Some(TrayAction::OpenConversation(unread.conv.clone())),
            )
        }));
    }
    out.push(Entry::Separator);
    let dnd = if timed {
        format!("{} \u{2022}", t("tray.dnd"))
    } else {
        t("tray.dnd").to_owned()
    };
    out.push(item(&dnd, None));
    for (key, choice) in [
        ("tray.dnd_1h", DndChoice::OneHour),
        ("tray.dnd_tomorrow", DndChoice::Tomorrow),
        ("tray.dnd_off", DndChoice::Off),
    ] {
        out.push(item(t(key), Some(TrayAction::Dnd(choice))));
    }
    out.push(Entry::Item {
        label: t("tray.mute_all").to_owned(),
        action: Some(TrayAction::Dnd(DndChoice::MuteAll)),
        checked: muted_all,
    });
    out.push(Entry::Separator);
    out.push(item(t("tray.quit"), Some(TrayAction::Quit)));
    out
}

/// The entries with their places.
pub struct Menu {
    entries: Vec<Entry>,
    /// The top and height of every entry.
    rows: Vec<(u16, u16)>,
    scale: f32,
    pub width: u16,
    pub height: u16,
}

/// A small positive length in pixels.
fn px(value: f32) -> u16 {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out = value.round().clamp(0.0, f32::from(u16::MAX)) as u16;
    out
}

impl Menu {
    /// `scale` is 1 at 96 dpi.
    pub fn new(entries: Vec<Entry>, scale: f32) -> Self {
        let mut top = px(4.0 * scale);
        let mut widest: f32 = 160.0 * scale;
        let rows = entries
            .iter()
            .map(|entry| {
                let height = match entry {
                    Entry::Separator => px(9.0 * scale),
                    Entry::Item { label, .. } => {
                        widest = widest.max(text::width(label, 14.0 * scale) + 40.0 * scale);
                        px(26.0 * scale)
                    }
                };
                let row = (top, height);
                top += height;
                row
            })
            .collect();
        Self {
            entries,
            rows,
            scale,
            width: px(widest.ceil()),
            height: top + px(4.0 * scale),
        }
    }

    /// The entry at `(x, y)` if it can be picked.
    pub fn hit(&self, x: i16, y: i16) -> Option<usize> {
        u16::try_from(x).ok().filter(|x| *x < self.width)?;
        let y = u16::try_from(y).ok()?;
        let index = self
            .rows
            .iter()
            .position(|&(top, height)| y >= top && y < top + height)?;
        self.action(index).map(|_| index)
    }

    pub fn action(&self, index: usize) -> Option<&TrayAction> {
        match self.entries.get(index)? {
            Entry::Item { action, .. } => action.as_ref(),
            Entry::Separator => None,
        }
    }

    /// The next entry that can be picked, down (`forward`) or up from `from`, wrapping round.
    pub fn step(&self, from: Option<usize>, forward: bool) -> Option<usize> {
        let n = self.entries.len();
        let start = from.unwrap_or(if forward { n - 1 } else { 0 });
        (1..=n)
            .map(|d| {
                if forward {
                    (start + d) % n
                } else {
                    (start + n - d) % n
                }
            })
            .find(|&i| self.action(i).is_some())
    }

    pub fn paint(&self, hover: Option<usize>) -> Canvas {
        let s = self.scale;
        let mut canvas = Canvas::new(self.width, self.height, BACKGROUND);
        // A one-pixel frame, so it stands out on a dark desktop.
        canvas.fill(0, 0, self.width, 1, LINE);
        canvas.fill(0, self.height - 1, self.width, 1, LINE);
        canvas.fill(0, 0, 1, self.height, LINE);
        canvas.fill(self.width - 1, 0, 1, self.height, LINE);
        for (i, (entry, &(top, height))) in self.entries.iter().zip(&self.rows).enumerate() {
            match entry {
                Entry::Separator => canvas.fill(
                    px(8.0 * s),
                    top + height / 2,
                    self.width - px(16.0 * s),
                    1,
                    LINE,
                ),
                Entry::Item {
                    label,
                    action,
                    checked,
                } => {
                    if hover == Some(i) && action.is_some() {
                        canvas.fill(1, top, self.width - 2, height, HOVER);
                    }
                    let color = if action.is_some() { TEXT } else { DIM };
                    let baseline = f32::from(top) + 18.0 * s;
                    canvas.text(24.0 * s, baseline, label, 14.0 * s, color);
                    if *checked {
                        // A filled square: Inter has no tick worth relying on.
                        canvas.fill(
                            px(9.0 * s),
                            top + px(9.0 * s),
                            px(8.0 * s),
                            px(8.0 * s),
                            TEXT,
                        );
                    }
                }
            }
        }
        canvas
    }
}

#[cfg(test)]
mod tests {
    use zalor_model::ConvId;
    use zalor_ui::UnreadConv;

    use super::*;

    fn model() -> TrayModel {
        TrayModel {
            signed_in: true,
            unread: 3,
            visible: true,
            top_unread: vec![UnreadConv {
                conv: ConvId::new("g1"),
                name: "Nhóm".into(),
                count: 3,
            }],
            ..TrayModel::default()
        }
    }

    fn labels(entries: &[Entry]) -> Vec<&str> {
        entries
            .iter()
            .map(|e| match e {
                Entry::Item { label, .. } => label.as_str(),
                Entry::Separator => "-",
            })
            .collect()
    }

    #[test]
    fn lists_the_important_actions() {
        let out = entries(&model(), 0, 1_000);
        assert_eq!(
            labels(&out),
            [
                "Hide zalor",
                "3 unread messages",
                "Nhóm (3)",
                "-",
                t("tray.dnd"),
                t("tray.dnd_1h"),
                t("tray.dnd_tomorrow"),
                t("tray.dnd_off"),
                t("tray.mute_all"),
                "-",
                t("tray.quit"),
            ]
        );
        let muted = entries(&model(), zalor_ui::mute::FOREVER, 1_000);
        assert!(matches!(&muted[8], Entry::Item { checked: true, .. }));
        let signed_out = entries(&TrayModel::default(), 0, 0);
        assert!(!labels(&signed_out).contains(&"Nhóm (3)"));
    }

    #[test]
    fn only_actions_can_be_picked() {
        let menu = Menu::new(entries(&model(), 0, 0), 1.0);
        let row = |i: usize| {
            let (top, height) = menu.rows[i];
            i16::try_from(top + height / 2).unwrap()
        };
        assert_eq!(menu.hit(10, row(0)), Some(0));
        assert_eq!(menu.hit(10, row(1)), None, "the count is a heading");
        assert_eq!(menu.hit(10, row(3)), None, "a separator");
        assert_eq!(menu.hit(-1, row(0)), None);
        assert_eq!(menu.hit(i16::try_from(menu.width).unwrap(), row(0)), None);
        assert_eq!(menu.action(10), Some(&TrayAction::Quit));
        assert_eq!(menu.step(None, true), Some(0));
        assert_eq!(menu.step(Some(0), true), Some(2));
        assert_eq!(menu.step(Some(0), false), Some(10));
        assert_eq!(menu.step(None, false), Some(10));
        let picture = menu.paint(Some(0));
        assert!(picture.pixels.contains(&HOVER) && picture.pixels.contains(&TEXT));
        assert!(Menu::new(entries(&model(), 0, 0), 2.0).height > menu.height + 100);
    }

    #[test]
    fn long_names_are_cut() {
        let Entry::Item { label, .. } = item(&"ữ".repeat(100), None) else {
            panic!("an item");
        };
        assert_eq!(label.chars().count(), MAX_LABEL + 1);
    }
}
