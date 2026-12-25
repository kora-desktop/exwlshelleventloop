//! What the user holds down, for a request that needs the press it came from.

/// The buttons of the pointer or the fingers that are down.
///
/// The compositor gives a drag only to the press that everything held since began with, as long
/// as that one is held itself: a second finger or button has no say.
#[derive(Debug)]
pub(crate) struct Held<T>(Vec<(T, Option<u32>)>);

impl<T> Default for Held<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: PartialEq> Held<T> {
    pub(crate) fn press(&mut self, what: T, serial: u32) {
        // Its release may have gone to someone else.
        self.release(&what);
        let first = self.0.is_empty().then_some(serial);
        self.0.push((what, first));
    }

    pub(crate) fn release(&mut self, what: &T) {
        self.0.retain(|(held, _)| held != what);
    }

    /// Nothing is held any more: the compositor took it for something else, such as a drag.
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    /// What is held stays so until its release, but none of it has a say any more: the
    /// compositor gave its press to something else, such as a popup.
    pub(crate) fn spend(&mut self) {
        self.0.iter_mut().for_each(|(_, serial)| *serial = None);
    }

    /// The serial of the press to ask with.
    pub(crate) fn serial(&self) -> Option<u32> {
        self.0.iter().find_map(|(_, serial)| *serial)
    }
}

/// The newest of the serials, which wrap around.
pub(crate) fn newest(serials: impl IntoIterator<Item = u32>) -> Option<u32> {
    serials
        .into_iter()
        .reduce(|a, b| if (b.wrapping_sub(a) as i32) > 0 { b } else { a })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_finger_has_no_say() {
        let mut held = Held::default();
        held.press(0, 7);
        held.press(1, 9);
        assert_eq!(held.serial(), Some(7));
        held.release(&0);
        assert_eq!(held.serial(), None, "the drag would never end");
        held.release(&1);
        held.press(0, 12);
        assert_eq!(held.serial(), Some(12));
    }

    #[test]
    fn a_press_that_was_spent_has_no_say_while_it_lasts() {
        let mut held = Held::default();
        held.press(0, 7);
        held.spend();
        assert_eq!(held.serial(), None);
        held.press(1, 9);
        assert_eq!(
            held.serial(),
            None,
            "the compositor still goes by the first"
        );
        held.release(&0);
        held.release(&1);
        held.press(0, 12);
        assert_eq!(held.serial(), Some(12));
    }

    #[test]
    fn the_newest_of_a_button_and_a_finger() {
        assert_eq!(newest([]), None);
        assert_eq!(newest([4, 9]), Some(9));
        assert_eq!(newest([9, 4]), Some(9));
        assert_eq!(newest([u32::MAX, 3]), Some(3), "they wrap around");
    }
}
