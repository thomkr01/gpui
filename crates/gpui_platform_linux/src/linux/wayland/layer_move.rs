use gpui::{Pixels, Point, px};

/// How far the pointer has to go before the first step. It has to be far enough to tell the two
/// ways of [`Follows`] apart.
const FIRST_STEP: Pixels = px(8.);

/// What a compositor measures pointer positions from while a button is held on a surface that
/// moves. The protocol doesn't say, and compositors differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Follows {
    /// The place the surface has now.
    Surface,
    /// The place the surface had when the button was pressed.
    Press,
}

/// A layer surface that the person drags. Layer-shell has no request for it as xdg-shell has, so
/// the client changes the margins.
pub(super) struct LayerMove {
    /// Where the surface was, and where in it the pointer was.
    from: Point<Pixels>,
    grab: Point<Pixels>,
    /// How far the mouse had moved in all before, from the relative pointer.
    travel: Point<Pixels>,
    /// What to take when the mouse tells no moves, such as the one of a virtual machine that gives
    /// only places.
    likely: Follows,
    /// Where the compositor shows the surface.
    shown: Point<Pixels>,
    /// Where it was asked to show it, until that is done.
    asked: Option<Point<Pixels>>,
    wanted: Point<Pixels>,
    released: bool,
}

impl LayerMove {
    pub(super) fn new(
        from: Point<Pixels>,
        grab: Point<Pixels>,
        travel: Point<Pixels>,
        likely: Follows,
    ) -> Self {
        Self {
            from,
            grab,
            travel,
            likely,
            shown: from,
            asked: None,
            wanted: from,
            released: false,
        }
    }

    /// The pointer is at `position` in the surface. Returns where the surface has to go now.
    pub(super) fn pointer_moved(
        &mut self,
        position: Point<Pixels>,
        travel: Point<Pixels>,
        follows: &mut Option<Follows>,
    ) -> Option<Point<Pixels>> {
        let offset = position - self.grab;
        let travelled = travel - self.travel;
        if follows.is_none() && self.shown != self.from && self.asked.is_none() {
            let away_from = |expected: Point<Pixels>| (offset - expected).magnitude();
            let moved = self.shown - self.from;
            *follows = Some(if travelled == Point::default() {
                self.likely
            } else if away_from(travelled) < away_from(travelled - moved) {
                Follows::Press
            } else {
                Follows::Surface
            });
        }
        match follows {
            Some(Follows::Press) => self.wanted = self.from + offset,
            Some(Follows::Surface) => self.wanted = self.shown + offset,
            // Both are the same before the first step, and unknown right after it.
            None if self.shown == self.from
                && offset.magnitude() >= f32::from(FIRST_STEP).into() =>
            {
                self.wanted = self.from + offset;
            }
            None => {}
        }
        self.next()
    }

    /// The compositor has moved the surface. Returns where it has to go next.
    pub(super) fn moved(&mut self) -> Option<Point<Pixels>> {
        if let Some(asked) = self.asked.take() {
            self.shown = asked;
        }
        self.next()
    }

    pub(super) fn release(&mut self) {
        self.released = true;
    }

    /// The button is up and the surface is where it was left.
    pub(super) fn is_over(&self) -> bool {
        self.released && self.asked.is_none()
    }

    /// One step at a time, or it isn't known what a position is measured from.
    fn next(&mut self) -> Option<Point<Pixels>> {
        let wanted = self.wanted.map(|at| at.round());
        if self.asked.is_some() || wanted == self.shown {
            return None;
        }
        self.asked = Some(wanted);
        self.asked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    /// Drags a surface along `path` in a compositor that tells positions like this, with steps
    /// that are done after the next `late` events. `moves`: the mouse tells them. Returns where
    /// the surface ends.
    fn drag(tells: Follows, path: &[(f32, f32)], late: usize, moves: bool) -> Point<Pixels> {
        let at = |(x, y): (f32, f32)| point(px(x), px(y));
        let from = at((100., 50.));
        let grab = at((10., 20.));
        let mut follows = None;
        let mut surface = from;
        let mut layer = LayerMove::new(from, grab, Point::default(), tells);
        let mut wait = None;
        for pointer in path {
            let measured_from = match tells {
                Follows::Surface => surface,
                Follows::Press => from,
            };
            let travel = at(*pointer);
            let position = from + grab + travel - measured_from;
            let told = if moves { travel } else { Point::default() };
            let mut step = layer.pointer_moved(position, told, &mut follows);
            wait = wait.map(|events: usize| events - 1);
            if step.is_some() {
                wait = Some(late);
            }
            while wait == Some(0) {
                surface = step.take().or(layer.asked).unwrap_or(surface);
                step = layer.moved();
                wait = step.map(|_| late);
            }
        }
        layer.release();
        while !layer.is_over() {
            surface = layer.asked.unwrap_or(surface);
            layer.moved();
        }
        assert_eq!(follows, Some(tells));
        surface
    }

    #[test]
    fn the_surface_ends_where_the_pointer_took_it() {
        let slow: Vec<_> = (0..60)
            .map(|step| (step as f32, step as f32 * 0.5))
            .collect();
        let fast: Vec<_> = (0..20)
            .map(|step| (step as f32 * 45., -30. * step as f32))
            .collect();
        let back = [(12., 0.), (24., 0.), (6., 3.), (0., 0.)];
        for tells in [Follows::Surface, Follows::Press] {
            for path in [&slow[..], &fast[..], &back[..]] {
                for (late, moves) in [(0, true), (1, true), (3, true), (0, false), (1, false)] {
                    if late == 3 && path.len() == back.len() {
                        continue;
                    }
                    let (x, y) = *path.last().unwrap();
                    let ends = drag(tells, path, late, moves);
                    let expected = point(px(100. + x).round(), px(50. + y).round());
                    assert_eq!(
                        ends,
                        expected,
                        "{tells:?}, {} events, {late} late",
                        path.len()
                    );
                }
            }
        }
    }

    #[test]
    fn a_trembling_hand_moves_nothing() {
        let mut layer = LayerMove::new(
            Point::default(),
            Point::default(),
            Point::default(),
            Follows::Press,
        );
        let near = point(px(3.), px(4.));
        assert_eq!(layer.pointer_moved(near, near, &mut None), None);
        layer.release();
        assert!(layer.is_over());
    }
}
