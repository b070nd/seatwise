//! Where things are on the screen, as the last draw left them: the input side asks what is under the pointer.

use super::model::ItemId;
use ratatui::layout::{Position, Rect};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Region {
    Tab(usize),
    Row(ItemId),
    /// The list's empty space, and the list as a whole (for the wheel).
    List,
    Card,
    /// The line between the list and the card: dragging it resizes them.
    Divider,
    /// An action of the action bar (by index into the frame's actions).
    Action(usize),
    /// A drop target in the drop bar (by index into the drag's drops).
    Drop(usize),
    /// A menu entry.
    Menu(usize),
    /// The question's buttons.
    Yes,
    No,
    /// A prompt's buttons.
    Ok,
    Cancel,
    /// A global key shown in the bar (w, q, ?).
    Key(char),
    /// A field's value at the top of the card (by index into the item's fields), and one of its buttons.
    Field(usize),
    FieldButton(usize, usize),
    /// A setting in the preset editor's list.
    EditorRow(usize),
}

#[derive(Debug, Default, Clone)]
pub struct HitMap {
    regions: Vec<(Rect, Region)>,
}

impl HitMap {
    pub fn clear(&mut self) {
        self.regions.clear();
    }

    pub fn add(&mut self, area: Rect, r: Region) {
        if area.width > 0 && area.height > 0 {
            self.regions.push((area, r));
        }
    }

    /// The region under (x, y): the one drawn last, so a popup wins over what is under it.
    pub fn at(&self, x: u16, y: u16) -> Option<&Region> {
        self.regions
            .iter()
            .rev()
            .find(|(a, _)| a.contains(Position { x, y }))
            .map(|(_, r)| r)
    }

    /// Where a region is (the first of its kind), for tests and keyboard drags.
    pub fn find(&self, r: &Region) -> Option<Rect> {
        self.regions.iter().find(|(_, x)| x == r).map(|(a, _)| *a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_drawn_wins() {
        let mut h = HitMap::default();
        h.add(Rect::new(0, 0, 10, 10), Region::Card);
        h.add(Rect::new(2, 2, 3, 1), Region::Yes);
        h.add(Rect::new(0, 0, 0, 5), Region::No); // empty: ignored
        assert_eq!(h.at(3, 2), Some(&Region::Yes));
        assert_eq!(h.at(1, 1), Some(&Region::Card));
        assert_eq!(h.at(20, 1), None);
        assert_eq!(h.find(&Region::Yes), Some(Rect::new(2, 2, 3, 1)));
    }
}
